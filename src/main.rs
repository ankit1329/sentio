//! Sentio ("I sense") — a featherweight resource monitor for a Windows developer machine.
//!
//!   sentio            start the background service if needed and open the dashboard
//!   sentio top        what is using the machine right now (text; --json, --mode, --top)
//!   sentio insight    ask the AI what matters right now (optional focus: cpu, memory, io…)
//!   sentio digest     today's digest (or `hour`); --generate writes the narrative
//!   sentio widget     show, hide or reset the floating widget (on | off | reset)
//!   sentio status     service, overhead and AI budget
//!   sentio stop       stop the background service
//!   sentio serve      run the service in the foreground

mod ai;
mod analysis;
mod classify;
mod collector;
mod aieval;
mod config;
mod desktop;
mod digest;
mod engine;
mod model;
mod paint;
mod popup;
mod provider;
mod report;
mod server;
mod stats;
mod store;
mod widget;
mod win;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::time::Duration;

use serde_json::{json, Value};

use config::Config;
use model::Mode;

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cfg = Config::load();
    let cmd = args.first().map(String::as_str).unwrap_or("open");
    if cmd != "serve" {
        follow_running_port(&mut cfg);
    }
    let flag = |name: &str| args.iter().any(|a| a == name);
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();

    let code = match cmd {
        "serve" => serve(cfg),
        // The popup when the tray runs, else the dashboard in the browser.
        "open" | "popup" => {
            if !ensure_running(&cfg) {
                std::process::exit(1);
            }
            desktop::allow_foreground();
            let shown = http(&cfg, "POST", "/api/popup", None).map(|b| b.contains("true")).unwrap_or(false);
            if !shown || cmd == "open" && flag("--dashboard") {
                open_browser(&format!("http://127.0.0.1:{}/", cfg.port));
            }
            0
        }
        "dashboard" => {
            if ensure_running(&cfg) {
                open_browser(&format!("http://127.0.0.1:{}/", cfg.port));
            }
            0
        }
        "start" => {
            if ensure_running(&cfg) {
                println!("Sentio running at http://127.0.0.1:{}/", cfg.port);
                0
            } else {
                1
            }
        }
        "stop" => match http(&cfg, "POST", "/api/quit", None) {
            Some(_) => {
                println!("Sentio stopped");
                0
            }
            None => {
                println!("Sentio is not running");
                0
            }
        },
        "status" => status(&cfg),
        "restart" => {
            let _ = http(&cfg, "POST", "/api/quit", None);
            for _ in 0..50 {
                if http(&cfg, "GET", "/api/ping", None).is_none() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            // The saved port, which may be the new one.
            if ensure_running(&Config::load()) { 0 } else { 1 }
        }
        "widget" => {
            let body = match args.get(1).map(String::as_str) {
                Some("on") | None => json!({"enabled": true}),
                Some("off") => json!({"enabled": false}),
                Some("reset") => json!({"enabled": true, "reset": true}),
                Some(other) => {
                    eprintln!("unknown option '{other}': use on, off or reset");
                    std::process::exit(1);
                }
            };
            if !ensure_running(&cfg) {
                std::process::exit(1);
            }
            if !cfg.ui.tray {
                eprintln!("The widget needs the tray: turn on \"Tray icon and popup\" in Settings and restart.");
                std::process::exit(1);
            }
            match http(&cfg, "POST", "/api/widget", Some(&body.to_string())).and_then(|b| serde_json::from_str::<Value>(&b).ok()) {
                Some(v) if v.get("error").is_none() => {
                    println!("Widget {}", if v["widget"]["enabled"] == true { "shown" } else { "hidden" });
                    0
                }
                _ => {
                    eprintln!("no answer from Sentio");
                    1
                }
            }
        }
        "ai-check" => {
            if !ensure_running(&cfg) {
                std::process::exit(1);
            }
            aieval::cli(&cfg, flag("--yes"), flag("--apply"))
        }
        "install" => install(&cfg, !flag("--no-autostart")),
        "uninstall" => uninstall(&cfg, flag("--purge")),
        "top" => {
            let mode = Mode::parse(&opt("--mode").unwrap_or_else(|| "app".into()));
            let n: usize = opt("--top").and_then(|v| v.parse().ok()).unwrap_or(cfg.top_n);
            let path = format!("/api/snapshot?mode={}&top={n}", mode.key());
            if ping_ready(&cfg) == Some(false) {
                wait_ready(&cfg);
            }
            let view: Value = match http(&cfg, "GET", &path, None).and_then(|b| serde_json::from_str(&b).ok()) {
                Some(v) => v,
                None => oneshot(mode, n),
            };
            if flag("--json") {
                println!("{}", serde_json::to_string_pretty(&view).unwrap_or_default());
            } else {
                print!("{}", report::text(&view));
            }
            0
        }
        "insight" => {
            let focus = args.get(1).filter(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| "overall".into());
            if focus != "overall" && model::Res::parse(&focus).is_none() {
                eprintln!("unknown focus '{focus}': use overall, cpu, memory, io, gpu, faults, handles or net");
                std::process::exit(1);
            }
            if !ensure_running(&cfg) {
                std::process::exit(1);
            }
            let body = json!({"focus": focus, "source": "cli", "force": flag("--fresh")}).to_string();
            match http(&cfg, "POST", "/api/insight", Some(&body)).and_then(|b| serde_json::from_str::<Value>(&b).ok()) {
                Some(v) if v.get("error").is_none() => {
                    let i = &v["insight"];
                    println!("[{}] {}", i["severity"].as_str().unwrap_or(""), i["headline"].as_str().unwrap_or(""));
                    for p in i["points"].as_array().into_iter().flatten() {
                        println!("  • {}", p.as_str().unwrap_or(""));
                    }
                    for a in i["actions"].as_array().into_iter().flatten() {
                        println!("  → {}", a.as_str().unwrap_or(""));
                    }
                    println!("  ({} · ${} · {}s)", v["model"].as_str().unwrap_or(""), v["cost_usd"], v["seconds"]);
                    0
                }
                Some(v) => {
                    eprintln!("{}", v["error"].as_str().unwrap_or("error"));
                    1
                }
                None => {
                    eprintln!("no answer from sentio");
                    1
                }
            }
        }
        "digest" => {
            let period = args.get(1).filter(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| "day".into());
            if !ensure_running(&cfg) {
                std::process::exit(1);
            }
            let res = if flag("--generate") {
                let body = json!({"period": period, "date": opt("--date")}).to_string();
                http(&cfg, "POST", "/api/digest", Some(&body))
            } else {
                let date = opt("--date").map(|d| format!("&date={d}")).unwrap_or_default();
                http(&cfg, "GET", &format!("/api/digest?period={period}{date}"), None)
            };
            match res.and_then(|b| serde_json::from_str::<Value>(&b).ok()) {
                Some(v) => match v["error"].as_str() {
                    Some(e) => {
                        eprintln!("{e}");
                        1
                    }
                    None => {
                        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                        0
                    }
                },
                None => {
                    eprintln!("no answer from Sentio");
                    1
                }
            }
        }
        other => {
            let help = matches!(other, "help" | "--help" | "-h" | "/?");
            if !help {
                eprintln!("unknown command '{other}'\n");
            }
            println!(
                "Sentio — lightweight resource monitor (double-click Sentio.exe; this is the command line)\n\n  sentio                 open the popup (starts the service); sentio dashboard for the browser view\n  sentio top [--mode app|project|process] [--top N] [--json]\n  sentio insight [overall|cpu|memory|io|gpu|faults|handles|net] [--fresh]\n  sentio digest [day|hour] [--date YYYY-MM-DD] [--generate]\n  sentio status | start | stop | restart | serve\n  sentio widget [on|off|reset]       the small floating widget (reset puts it back in its corner)\n  sentio ai-check [--yes] [--apply]   find the cheapest model and effort that still gives good insights\n  sentio install [--no-autostart]    per-user install: PATH, Start Menu, start at login\n  sentio uninstall [--purge]         remove it (--purge also deletes %USERPROFILE%\\.sentio)\n\nConfig: %USERPROFILE%\\.sentio\\config.json"
            );
            if help { 0 } else { 1 }
        }
    };
    std::process::exit(code);
}

fn serve(cfg: Config) -> i32 {
    let listener = match TcpListener::bind(("127.0.0.1", cfg.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("sentio: cannot listen on 127.0.0.1:{} ({e}); is it already running?", cfg.port);
            return 1;
        }
    };
    std::panic::set_hook(Box::new(|info| {
        store::append_line(&store::data_dir().join("sentio.log"), &format!("{} panic: {info}", chrono::Local::now().to_rfc3339()));
    }));
    // Lets the command line find this instance even after the saved port changes.
    let _ = std::fs::create_dir_all(store::data_dir());
    let _ = std::fs::write(running_port_file(), cfg.port.to_string());
    digest::housekeeping(cfg.history_days);
    let tray = cfg.ui.tray;
    let shared = engine::Shared::new(cfg);
    let s = shared.clone();
    std::thread::Builder::new().name("engine".into()).spawn(move || engine::run(s)).expect("spawn engine");
    if tray {
        // The tray and popup need the main thread's message loop; HTTP moves aside.
        let s = shared.clone();
        std::thread::Builder::new().name("http".into()).spawn(move || server::serve(s, listener)).expect("spawn http");
        desktop::run_tray(shared);
    }
    server::serve(shared, listener);
    0
}

fn running_port_file() -> std::path::PathBuf {
    store::data_dir().join("running-port")
}

/// A port changed in Settings applies only after a restart: until then, talk to
/// the service where it actually is, so `stop` works and no second one starts.
fn follow_running_port(cfg: &mut Config) {
    let Some(port) = std::fs::read_to_string(running_port_file()).ok().and_then(|s| s.trim().parse::<u16>().ok()) else { return };
    if port != cfg.port {
        let mut probe = cfg.clone();
        probe.port = port;
        if ping_ready(&probe).is_some() {
            cfg.port = port;
        }
    }
}

/// One request to the local service; None when it is not running.
pub(crate) fn http(cfg: &Config, method: &str, path: &str, body: Option<&str>) -> Option<String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], cfg.port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(400)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(200))).ok()?;
    let body = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Sentio: cli\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        cfg.port,
        body.len()
    );
    s.write_all(req.as_bytes()).ok()?;
    let mut resp = String::new();
    s.read_to_string(&mut resp).ok()?;
    resp.split_once("\r\n\r\n").map(|(_, b)| b.to_string())
}

fn ensure_running(cfg: &Config) -> bool {
    match ping_ready(cfg) {
        Some(true) => return true,
        Some(false) => return wait_ready(cfg),
        None => {}
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(_) => return false,
    };
    // Keep this console's output handles out of the service, or a caller that pipes
    // our output (e.g. `sentio-cli start | Out-Null`) would wait for the service to exit.
    unsafe {
        use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
        for s in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            SetHandleInformation(GetStdHandle(s), HANDLE_FLAG_INHERIT, 0);
        }
    }
    let spawned = std::process::Command::new(exe)
        .arg("serve")
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if spawned.is_err() {
        eprintln!("sentio: could not start the service");
        return false;
    }
    wait_ready(cfg)
}

/// Some(ready) when the service answers, None when it is not running.
fn ping_ready(cfg: &Config) -> Option<bool> {
    let v: Value = serde_json::from_str(&http(cfg, "GET", "/api/ping", None)?).ok()?;
    Some(v["ready"].as_bool().unwrap_or(true))
}

/// Waits until the service has published its first sample (up to 40 s: the first run of a
/// new build can be held up by antivirus scanning it).
fn wait_ready(cfg: &Config) -> bool {
    for _ in 0..266 {
        if ping_ready(cfg) == Some(true) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    eprintln!("Sentio is still starting (the first run of a new build can take a minute); try again shortly.");
    false
}

fn install_dir() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(store::data_dir);
    base.join("Programs").join("sentio")
}

fn powershell(script: &str) -> bool {
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Per-user install, no admin: copies both binaries, adds the folder to the user
/// PATH, creates a Start Menu shortcut and (by default) starts at login.
fn install(cfg: &Config, autostart: bool) -> i32 {
    let dir = install_dir();
    let Ok(me) = std::env::current_exe() else { return 1 };
    let src_dir = me.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("cannot create {}: {e}", dir.display());
        return 1;
    }
    let same = src_dir.canonicalize().ok() == dir.canonicalize().ok();
    if !same {
        let _ = http(cfg, "POST", "/api/quit", None);
        std::thread::sleep(Duration::from_millis(1800));
        for name in ["sentio-cli.exe", "Sentio.exe"] {
            let from = src_dir.join(name);
            if !from.exists() {
                eprintln!("{} is missing next to sentio-cli.exe; build both binaries first", name);
                return 1;
            }
            if let Err(e) = std::fs::copy(&from, dir.join(name)) {
                eprintln!("cannot copy {name}: {e}");
                return 1;
            }
        }
    }
    // Only `bin` goes on PATH: with the install folder itself there, typing `sentio`
    // would run the windowless Sentio.exe and print nothing.
    let bin = dir.join("bin");
    if let Err(e) = std::fs::create_dir_all(&bin).and_then(|_| std::fs::write(bin.join("sentio.cmd"), "@\"%~dp0..\\sentio-cli.exe\" %*\r\n")) {
        eprintln!("cannot write the sentio command: {e}");
        return 1;
    }
    let d = dir.display().to_string().replace('\'', "''");
    let script = format!(
        "$d='{d}'; $b=\"$d\\bin\";\
         $p=[Environment]::GetEnvironmentVariable('Path','User'); if(-not $p){{$p=''}};\
         $keep=@(($p -split ';') | Where-Object {{ $_ -and $_ -ne $d -and $_ -ne $b }});\
         [Environment]::SetEnvironmentVariable('Path',(($keep + $b) -join ';'),'User');\
         $s=(New-Object -ComObject WScript.Shell).CreateShortcut([Environment]::GetFolderPath('Programs')+'\\Sentio.lnk');\
         $s.TargetPath=\"$d\\Sentio.exe\"; $s.Arguments='open'; $s.Description='Sentio resource monitor'; $s.WorkingDirectory=$d; $s.Save();\
         {}",
        if autostart {
            "Set-ItemProperty -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run' -Name 'Sentio' -Value (\"`\"$d\\Sentio.exe`\" start\")"
        } else {
            "Remove-ItemProperty -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run' -Name 'Sentio' -ErrorAction SilentlyContinue"
        }
    );
    if !powershell(&script) {
        eprintln!("PATH / shortcut / autostart setup failed");
        return 1;
    }
    let _ = std::process::Command::new(dir.join("sentio-cli.exe")).arg("start").status();
    println!("Installed to {}", dir.display());
    println!("  • on your PATH (open a new terminal to use `sentio`)");
    println!("  • Start Menu: Sentio");
    println!("  • {}", if autostart { "starts at login" } else { "does not start at login" });
    println!("Dashboard: http://127.0.0.1:{}/", cfg.port);
    0
}

fn uninstall(cfg: &Config, purge: bool) -> i32 {
    let _ = http(cfg, "POST", "/api/quit", None);
    let dir = install_dir();
    let d = dir.display().to_string().replace('\'', "''");
    let script = format!(
        "$d='{d}';\
         Remove-ItemProperty -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run' -Name 'Sentio' -ErrorAction SilentlyContinue;\
         Remove-Item ([Environment]::GetFolderPath('Programs')+'\\Sentio.lnk') -ErrorAction SilentlyContinue;\
         $p=[Environment]::GetEnvironmentVariable('Path','User');\
         if($p){{[Environment]::SetEnvironmentVariable('Path',((($p -split ';') | Where-Object {{ $_ -and $_ -ne $d -and $_ -ne \"$d\\bin\" }}) -join ';'),'User')}}"
    );
    powershell(&script);
    if purge {
        // A key pasted into Settings lives in Credential Manager, not in the data folder.
        for p in provider::ALL {
            let _ = p.set_key("");
        }
    }
    // The running exe may live in the folder: delete it after this process exits.
    let mut cmd = format!("ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display());
    if purge {
        cmd.push_str(&format!(" & rmdir /s /q \"{}\"", store::data_dir().display()));
    }
    let _ = std::process::Command::new("cmd").args(["/C", &cmd]).creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS).spawn();
    println!("Sentio removed{}", if purge { " (data deleted too)" } else { "; your data stays in %USERPROFILE%\\.sentio" });
    0
}

pub(crate) fn open_browser(url: &str) {
    // Straight to the shell: `cmd /c start` would cut an address short at its first "&".
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (verb, url) = (wide("open"), wide(url));
    unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), 1);
    }
}

fn status(cfg: &Config) -> i32 {
    let Some(ping) = http(cfg, "GET", "/api/ping", None).and_then(|b| serde_json::from_str::<Value>(&b).ok()) else {
        println!("Sentio is not running (start it with `sentio start`)");
        return 0;
    };
    let view: Value = http(cfg, "GET", "/api/snapshot?top=1", None).and_then(|b| serde_json::from_str(&b).ok()).unwrap_or(Value::Null);
    let me = &view["me"];
    let ai = &view["ai"];
    println!("Sentio {} · pid {} · http://127.0.0.1:{}/", ping["version"].as_str().unwrap_or(""), ping["pid"], cfg.port);
    println!(
        "overhead: {:.2}% cpu, {} private, sampling every {} ms",
        me["cpu"].as_f64().unwrap_or(0.0),
        model::bytes(me["private"].as_f64().unwrap_or(0.0)),
        me["sample_ms"]
    );
    println!(
        "ai: {} · {} · ${} of ${} this month ({} calls){}",
        match (ai["enabled"].as_bool().unwrap_or(false), ai["credentials"].as_bool().unwrap_or(false)) {
            (false, _) => "off",
            (true, false) => "no credentials (see Settings)",
            (true, true) => "on",
        },
        ai["model"].as_str().unwrap_or(""),
        ai["spent_usd"],
        ai["budget_usd"],
        ai["calls"],
        ai["last_error"].as_str().map(|e| format!("\n    last error: {e}")).unwrap_or_default()
    );
    0
}

/// `sentio top` without the service: two samples a second apart, no history.
fn oneshot(mode: Mode, n: usize) -> Value {
    let mut c = collector::Collector::new();
    c.wait_for_counters();
    c.sample(true, true);
    std::thread::sleep(Duration::from_millis(1000));
    let (sys, procs) = c.sample(true, true);
    let apps = analysis::group(&procs, Mode::App);
    let groups = if mode == Mode::App { apps.clone() } else { analysis::group(&procs, mode) };
    let headline = analysis::headline(&sys, &apps, &[]);
    let mut tops = serde_json::Map::new();
    for r in model::Res::ALL {
        tops.insert(r.key().into(), json!(analysis::top(&groups, &procs, r, n, &sys, None)));
    }
    let me = procs.iter().find(|p| p.pid == std::process::id());
    json!({
        "mode": mode.key(), "system": sys, "headline": headline, "findings": [], "tops": tops,
        "me": {"cpu": me.map(|p| p.cpu).unwrap_or(0.0), "private": me.map(|p| p.private).unwrap_or(0), "sample_ms": "one-shot"},
    })
}
