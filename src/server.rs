//! A deliberately tiny HTTP/1.1 server on 127.0.0.1: one thread per connection,
//! Server-Sent Events for live updates. No framework, no async runtime.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{json, Value};

use crate::engine::Shared;
use crate::model::*;
use crate::report;
use crate::win;

const INDEX: &str = include_str!("ui/index.html");
const SETTINGS: &str = include_str!("ui/settings.html");
const THEMES: &str = include_str!("ui/themes.css");
const FAVICON: &str = include_str!("../assets/favicon.svg");

pub struct Req {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Req {
    fn q(&self, k: &str) -> Option<&str> {
        self.query.get(k).map(String::as_str)
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// Every stat for the pickers in Settings; `missing` when this PC does not report it.
fn stat_list(shared: &Shared) -> Vec<Value> {
    let snap = shared.current();
    crate::stats::ALL
        .iter()
        .map(|s| {
            // the drive's temperature is only read while something shows it
            let missing = s.id != "ssd" && snap.seq > 0 && crate::stats::value(s.id, &snap.system, Some("-"), 1).number == "–";
            json!({"id": s.id, "name": s.name, "group": s.group, "icon": s.icon, "missing": missing})
        })
        .collect()
}

pub fn serve(shared: Arc<Shared>, listener: TcpListener) {
    for stream in listener.incoming().flatten() {
        let s = shared.clone();
        let _ = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || handle(s, stream));
    }
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                // `get`, not indexing: "%é" would otherwise split a character and panic.
                if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(v);
                    i += 2;
                } else {
                    out.push(b'%');
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn read_req(stream: &TcpStream) -> Option<Req> {
    let mut r = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = HashMap::new();
    let mut total = 0usize;
    loop {
        let mut h = String::new();
        let n = r.read_line(&mut h).ok()?;
        total += n;
        if n == 0 || h == "\r\n" || h == "\n" || total > 16 * 1024 {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0).min(64 * 1024);
    let mut body = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut body).ok()?;
    }
    let (path, qs) = target.split_once('?').unwrap_or((&target, ""));
    let query = qs
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (url_decode(k), url_decode(v))
        })
        .collect();
    Some(Req { method, path: path.to_string(), query, headers, body })
}

fn respond(stream: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn send_json(stream: &mut TcpStream, v: &Value) {
    respond(stream, "200 OK", "application/json; charset=utf-8", v.to_string().as_bytes());
}

fn send_err(stream: &mut TcpStream, status: &str, msg: &str) {
    respond(stream, status, "application/json; charset=utf-8", json!({ "error": msg }).to_string().as_bytes());
}

fn handle(shared: Arc<Shared>, mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Some(req) = read_req(&stream) else { return };

    // DNS-rebinding guard: only answer requests addressed to this machine.
    let port = shared.port;
    let host = req.headers.get("host").map(String::as_str).unwrap_or("");
    if host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}") {
        return send_err(&mut stream, "403 Forbidden", "bad host");
    }
    // CSRF guard: web pages cannot add a custom header cross-origin without a preflight we never answer.
    if req.method == "POST" && !req.headers.contains_key("x-sentio") {
        return send_err(&mut stream, "403 Forbidden", "missing X-Sentio header");
    }

    let mode = Mode::parse(req.q("mode").unwrap_or("app"));
    let n: usize = req.q("top").and_then(|v| v.parse().ok()).unwrap_or(shared.cfg().top_n).clamp(1, 50);

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => respond(&mut stream, "200 OK", "text/html; charset=utf-8", INDEX.as_bytes()),
        ("GET", "/favicon.svg") => respond(&mut stream, "200 OK", "image/svg+xml", FAVICON.as_bytes()),
        ("GET", "/settings") => respond(&mut stream, "200 OK", "text/html; charset=utf-8", SETTINGS.as_bytes()),
        ("GET", "/themes.css") => respond(&mut stream, "200 OK", "text/css; charset=utf-8", THEMES.as_bytes()),
        ("GET", "/api/config") => send_json(
            &mut stream,
            &json!({
                "config": live_config(&shared),
                "hotkey_error": shared.hotkey_error.lock().unwrap().clone(),
                "providers": crate::provider::ALL.iter().map(|p| p.describe()).collect::<Vec<_>>(),
                "themes": crate::paint::theme_ids().map(|id| json!({"id": id, "name": crate::paint::theme_name(id)})).collect::<Vec<_>>(),
                "designs": crate::widget::DESIGNS,
                "stats": stat_list(&shared),
                "efforts": crate::config::EFFORTS,
                "running_port": shared.port,
                "ai": shared.ai.status(),
            }),
        ),
        ("POST", "/api/config") => match serde_json::from_slice::<crate::config::Config>(&req.body) {
            Ok(mut c) => {
                let before = live_config(&shared);
                if c.ui.hotkey != before.ui.hotkey
                    && let Some(problem) = crate::desktop::hotkey_problem(&c.ui.hotkey) {
                        return send_err(&mut stream, "400 Bad Request", &problem);
                    }
                // A model picked by hand is final: the automatic model check must not replace it.
                if c.ai.model != before.ai.model || c.ai.effort != before.ai.effort {
                    c.ai.chosen_by = "chosen by you".into();
                }
                let saved = shared.set_cfg(c);
                if saved.ui.start_at_login != before.ui.start_at_login {
                    set_autostart(saved.ui.start_at_login);
                }
                send_json(&mut stream, &json!({"config": saved, "restart_needed": saved.port != shared.port || saved.ui.tray != before.ui.tray}));
            }
            Err(e) => send_err(&mut stream, "400 Bad Request", &format!("invalid settings: {e}")),
        },
        ("POST", "/api/ai/key") => match crate::provider::get(&shared.ai.cfg().provider).set_key(req.json()["key"].as_str().unwrap_or("")) {
            Ok(()) => {
                // Whoever pastes a key wants to use it.
                let mut c = shared.cfg();
                if !c.ai.enabled && !req.json()["key"].as_str().unwrap_or("").trim().is_empty() {
                    c.ai.enabled = true;
                    shared.set_cfg(c);
                }
                send_json(&mut stream, &shared.ai.status());
            }
            Err(e) => send_err(&mut stream, "400 Bad Request", &e),
        },
        ("GET", "/api/fonts") => send_json(&mut stream, &json!(crate::paint::installed_fonts())),
        // The widget drawn with settings that may not be saved yet.
        ("GET", "/api/widget/preview") => {
            let cfg = serde_json::from_str(req.q("widget").unwrap_or("{}")).map(|w| crate::config::Config { widget: w, ..Default::default() }.sanitized().widget);
            let scale = req.q("scale").and_then(|v| v.parse().ok()).unwrap_or(1.0f32).clamp(0.5, 4.0);
            match cfg.ok().and_then(|w| {
                let view = crate::widget::View {
                    app_theme: req.q("theme").unwrap_or("night"),
                    light: req.q("light") == Some("1"),
                    decimals: req.q("decimals").and_then(|d| d.parse().ok()).unwrap_or(1),
                    taskbar: req.q("taskbar") == Some("1"),
                };
                crate::widget::preview(&shared, &w, &view, scale)
            }) {
                Some(bmp) => respond(&mut stream, "200 OK", "image/bmp", &bmp),
                None => send_err(&mut stream, "400 Bad Request", "cannot draw this widget"),
            }
        }
        ("GET", "/api/popup/preview") => {
            let ui = serde_json::from_str(req.q("ui").unwrap_or("{}")).map(|u| crate::config::Config { ui: u, ..Default::default() }.sanitized().ui);
            let number = |k: &str, or: f32| req.q(k).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(or);
            match ui.ok().and_then(|u| crate::popup::preview(&shared, u, number("room", 1000.0).clamp(300.0, 2000.0), number("scale", 1.0).clamp(0.5, 3.0))) {
                Some(bmp) => respond(&mut stream, "200 OK", "image/bmp", &bmp),
                None => send_err(&mut stream, "400 Bad Request", "cannot draw this popup"),
            }
        }
        // {"enabled": true|false, "reset": true}: what `sentio widget` and Settings use.
        ("POST", "/api/widget") => {
            let b = req.json();
            let mut c = shared.cfg();
            if let Some(on) = b["enabled"].as_bool() {
                c.widget.enabled = on;
            }
            if b["reset"].as_bool() == Some(true) {
                c.widget.forget_place();
            }
            send_json(&mut stream, &json!({"widget": shared.set_cfg(c).widget}));
        }
        ("POST", "/api/popup") => send_json(&mut stream, &json!({"ok": crate::desktop::toggle_popup()})),
        ("GET", "/api/ai/check") => send_json(&mut stream, &json!({"estimate": crate::aieval::estimate(&shared), "last": crate::aieval::last()})),
        ("POST", "/api/ai/check") => {
            let b = req.json();
            if !b["confirm"].as_bool().unwrap_or(false) {
                send_json(&mut stream, &crate::aieval::estimate(&shared));
            } else {
                match crate::aieval::run(&shared, b["apply"].as_bool().unwrap_or(false)) {
                    Ok(v) => send_json(&mut stream, &v),
                    Err(e) => send_err(&mut stream, "502 Bad Gateway", &e),
                }
            }
        }
        ("GET", "/api/ping") => send_json(
            &mut stream,
            &json!({"ok": true, "ready": shared.current().seq > 0, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION")}),
        ),
        ("GET", "/api/snapshot") => {
            shared.touch();
            send_json(&mut stream, &shared.view(mode, n));
        }
        ("GET", "/api/top") => {
            shared.touch();
            let v = shared.view(mode, n);
            respond(&mut stream, "200 OK", "text/plain; charset=utf-8", report::text(&v).as_bytes());
        }
        ("GET", "/api/stream") => stream_events(&shared, stream, mode, n),
        ("GET", "/api/history") => {
            let m: u64 = req.q("minutes").and_then(|v| v.parse().ok()).unwrap_or(60);
            let pts = shared.hist.read().unwrap().since(m);
            send_json(&mut stream, &json!(pts));
        }
        ("GET", "/api/group") => {
            shared.touch();
            let key = req.q("key").unwrap_or("").to_string();
            send_json(&mut stream, &group_detail(&shared, mode, &key));
        }
        ("GET", "/api/processes") => {
            shared.touch();
            let s = shared.current();
            let res = Res::parse(req.q("sort").unwrap_or("cpu")).unwrap_or(Res::Cpu);
            let limit: usize = req.q("limit").and_then(|v| v.parse().ok()).unwrap_or(100);
            let mut v: Vec<&Proc> = s.procs.iter().collect();
            v.sort_by(|a, b| res.of_proc(b).total_cmp(&res.of_proc(a)));
            v.truncate(limit);
            send_json(&mut stream, &json!(v));
        }
        ("GET", "/api/ports") => {
            let s = shared.current();
            let all = req.q("all") == Some("1");
            let mut ports: Vec<Value> = s
                .procs
                .iter()
                .filter(|p| all || !(p.pid == 4 || &*p.app == "Windows services" || &*p.app == "Windows core"))
                .flat_map(|p| {
                    p.listen.iter().map(move |port| {
                        json!({"port": port, "pid": p.pid, "label": p.label, "app": p.app, "project": p.project,
                               "idle_min": p.idle_secs / 60, "memory": p.ram})
                    })
                })
                .collect();
            ports.sort_by_key(|v| v["port"].as_u64().unwrap_or(0));
            send_json(&mut stream, &json!(ports));
        }
        ("GET", "/api/insights") => send_json(&mut stream, &json!(shared.ai.recent())),
        ("GET", "/api/budget") => send_json(&mut stream, &shared.ai.status()),
        ("POST", "/api/insight") => {
            let b = req.json();
            let focus = b["focus"].as_str().unwrap_or("overall").to_string();
            let key = b["key"].as_str().map(String::from);
            let mode = Mode::parse(b["mode"].as_str().unwrap_or("app"));
            let source = b["source"].as_str().unwrap_or("manual").to_string();
            let force = b["force"].as_bool().unwrap_or(false);
            match shared.ai.insight(&shared, &focus, key, mode, &source, force) {
                Ok(v) => send_json(&mut stream, &json!(v)),
                Err(e) => send_err(&mut stream, "502 Bad Gateway", &e),
            }
        }
        ("GET", "/api/digest") => {
            let period = req.q("period").unwrap_or("day").to_string();
            match shared.ai.digest(&shared, &period, req.q("date"), false) {
                Ok(v) => send_json(&mut stream, &v),
                Err(e) => send_err(&mut stream, "500 Internal Server Error", &e),
            }
        }
        ("POST", "/api/digest") => {
            let b = req.json();
            let period = b["period"].as_str().unwrap_or("day").to_string();
            match shared.ai.digest(&shared, &period, b["date"].as_str(), true) {
                Ok(v) => send_json(&mut stream, &v),
                Err(e) => send_err(&mut stream, "502 Bad Gateway", &e),
            }
        }
        ("POST", "/api/restart") => {
            // A detached `sentio-cli restart` outlives this process and starts the next one.
            use std::os::windows::process::CommandExt;
            let spawned = std::env::current_exe().and_then(|exe| {
                std::process::Command::new(exe)
                    .arg("restart")
                    .creation_flags(0x0800_0000) // no console window
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
            });
            match spawned {
                Ok(_) => send_json(&mut stream, &json!({"ok": true, "port": shared.cfg().port})),
                Err(e) => send_err(&mut stream, "500 Internal Server Error", &format!("could not restart: {e}")),
            }
        }
        ("POST", "/api/quit") => {
            send_json(&mut stream, &json!({"ok": true}));
            shared.stop();
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(1500));
                std::process::exit(0);
            });
        }
        _ => send_err(&mut stream, "404 Not Found", "not found"),
    }
}

/// The saved settings, with "start at sign-in" read from Windows itself: `install`
/// and Task Manager change the Run entry without touching config.json.
fn live_config(shared: &Shared) -> crate::config::Config {
    let mut c = shared.cfg();
    c.ui.start_at_login = win::autostart_enabled();
    c
}

/// Start at login: a per-user Run entry pointing at the windowless launcher next to this exe.
fn set_autostart(on: bool) {
    use std::os::windows::process::CommandExt;
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut cmd = std::process::Command::new("reg");
    if on {
        let launcher = std::env::current_exe().map(|p| p.with_file_name("Sentio.exe")).unwrap_or_default();
        cmd.args(["add", key, "/v", "Sentio", "/t", "REG_SZ", "/d", &format!("\"{}\" start", launcher.display()), "/f"]);
    } else {
        cmd.args(["delete", key, "/v", "Sentio", "/f"]);
    }
    let _ = cmd.creation_flags(0x0800_0000).status();
}

struct ClientGuard<'a>(&'a Shared);
impl Drop for ClientGuard<'_> {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::Relaxed);
    }
}

fn stream_events(shared: &Shared, mut stream: TcpStream, mode: Mode, n: usize) {
    shared.clients.fetch_add(1, Ordering::Relaxed);
    let _guard = ClientGuard(shared);
    shared.touch();
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n";
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut last = 0u64;
    loop {
        let seq = shared.wait_next(last, Duration::from_secs(15));
        let msg = if seq > last {
            last = seq;
            format!("data: {}\n\n", shared.view(mode, n))
        } else {
            ": ping\n\n".to_string()
        };
        if stream.write_all(msg.as_bytes()).is_err() || stream.flush().is_err() {
            return;
        }
        if shared.quit.load(Ordering::Relaxed) {
            return;
        }
    }
}

fn group_detail(shared: &Shared, mode: Mode, key: &str) -> Value {
    let s = shared.current();
    let groups = s.groups(mode);
    let Some(g) = groups.iter().find(|g| g.key == key) else {
        return json!({"error": "group not found (it may have exited)"});
    };
    let by_pid: HashMap<u32, &Proc> = s.procs.iter().map(|p| (p.pid, p)).collect();
    let mut members: Vec<&Proc> = g.pids.iter().filter_map(|p| by_pid.get(p).copied()).collect();
    members.sort_by(|a, b| (b.cpu * 1e9 + b.private as f64).total_cmp(&(a.cpu * 1e9 + a.private as f64)));
    let list: Vec<Value> = members
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut v = serde_json::to_value(p).unwrap_or(Value::Null);
            // Paths and command lines only for what is on screen, read on demand.
            if i < 40 {
                let d = win::proc_detail(p.pid, true);
                v["path"] = json!(d.path);
                v["cmdline"] = json!(d.cmdline.map(|c| c.chars().take(600).collect::<String>()));
                v["cwd"] = json!(d.cwd);
            }
            v
        })
        .collect();
    let hist = shared.hist.read().unwrap();
    let series: serde_json::Map<String, Value> =
        Res::ALL.iter().map(|r| (r.key().to_string(), json!(hist.spark(mode, key, *r)))).collect();
    json!({"group": g, "members": list, "series": series})
}

#[cfg(test)]
mod tests {
	use super::url_decode;

	#[test]
	fn decodes_without_panicking() {
		assert_eq!(url_decode("p%3Aa+b"), "p:a b");
		assert_eq!(url_decode("%é"), "%é");
		assert_eq!(url_decode("%aé%"), "%aé%");
	}
}
