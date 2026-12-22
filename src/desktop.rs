//! The desktop shell, in two processes so the always-on part stays featherweight:
//!
//! * **tray** (inside the service): the notification-area icon whose core shows the
//!   machine's state, its menu, and the global shortcut. No WebView is ever loaded here.
//! * **popup** (`sentio ui`, started on demand): a liquid-glass window — real Windows
//!   acrylic behind a transparent WebView2 page. It hides on blur or Esc and exits a
//!   minute after it was last hidden, returning every byte. Within that minute a toggle
//!   reaches it through a named event, so reopening is instant.

use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Threading::{CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, INFINITE};

use crate::engine::Shared;

const POPUP_W: f64 = 400.0;
const KEEP_WARM: Duration = Duration::from_secs(60);
const EVENT_MODIFY_STATE: u32 = 0x0002;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn toggle_event_name(port: u16) -> Vec<u16> {
    wide(&format!("Local\\SentioPopupToggle-{port}"))
}

fn anchor_file() -> std::path::PathBuf {
    crate::store::data_dir().join("popup-anchor")
}

/// Lets whichever process shows the popup next take the foreground (Windows only lets
/// the process that received the last input do that).
pub fn allow_foreground() {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX) };
}

// ================================================================== tray (service)

enum TrayEvent {
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    Toggle,
}

static TRAY_PROXY: OnceLock<Mutex<EventLoopProxy<TrayEvent>>> = OnceLock::new();

/// Opens or closes the popup from another thread (`sentio popup`, Start Menu). False
/// when the tray is not running.
pub fn toggle_popup() -> bool {
    TRAY_PROXY.get().map(|p| p.lock().unwrap().send_event(TrayEvent::Toggle).is_ok()).unwrap_or(false)
}

/// Icon resource ids, compiled into the exe from brand/ico (see assets/sentio.rc).
fn load_icon(state: &str, light_taskbar: bool) -> Option<Icon> {
    let base = if light_taskbar { 20 } else { 10 };
    let id = base
        + match state {
            "calm" => 1,
            "busy" => 2,
            "strained" => 3,
            "critical" => 4,
            _ => 0,
        };
    Icon::from_resource(id, None).ok()
}

/// Windows reports the taskbar's theme separately from the apps' theme.
fn taskbar_is_light() -> bool {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let val = wide("SystemUsesLightTheme");
    let mut data: u32 = 0;
    let mut size: u32 = 4;
    let rc = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut data as *mut u32 as *mut _, &mut size)
    };
    rc == 0 && data == 1
}

/// Why `s` cannot be the popup shortcut; None when it is fine (empty disables it).
pub fn hotkey_problem(s: &str) -> Option<String> {
    if s.trim().is_empty() {
        return None;
    }
    if parse_hotkey(s).is_none() {
        return Some(format!("“{s}” is not a shortcut Sentio understands. Try something like Ctrl+Alt+S."));
    }
    let lower = s.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('+').map(str::trim).collect();
    let modified = parts.iter().any(|p| matches!(*p, "ctrl" | "control" | "alt" | "super" | "win" | "cmd"));
    let function_key = parts.iter().any(|p| p.len() > 1 && p.starts_with('f') && p[1..].parse::<u8>().is_ok());
    // A bare letter (or Shift+letter) would swallow ordinary typing in every app.
    (!modified && !function_key).then(|| format!("“{s}” needs Ctrl, Alt or Win, or it would capture normal typing."))
}

/// Registers the configured shortcut and records why, if it could not be.
fn register_hotkey(shared: &Shared, mgr: &GlobalHotKeyManager, text: &str) -> Option<HotKey> {
    let mut error = hotkey_problem(text);
    let mut registered = None;
    if error.is_none()
        && let Some(hk) = parse_hotkey(text) {
            match mgr.register(hk) {
                Ok(()) => registered = Some(hk),
                Err(_) => error = Some(format!("{text} is already used by another program. Pick a different shortcut.")),
            }
        }
    *shared.hotkey_error.lock().unwrap() = error;
    registered
}

/// "Ctrl+Alt+S" → the global-hotkey crate's "ctrl+alt+KeyS".
fn parse_hotkey(s: &str) -> Option<HotKey> {
    if s.trim().is_empty() {
        return None;
    }
    let parts: Vec<String> = s
        .split('+')
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(|p| {
            let l = p.to_ascii_lowercase();
            match l.as_str() {
                "ctrl" | "control" | "alt" | "shift" | "super" | "cmd" => l,
                "win" => "super".into(),
                _ if p.len() == 1 && p.chars().all(|c| c.is_ascii_alphabetic()) => format!("Key{}", p.to_ascii_uppercase()),
                _ if p.len() == 1 && p.chars().all(|c| c.is_ascii_digit()) => format!("Digit{p}"),
                _ => {
                    let mut c = p.chars();
                    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                }
            }
        })
        .collect();
    HotKey::from_str(&parts.join("+")).ok()
}

struct PopupLauncher {
    port: u16,
    child: Option<std::process::Child>,
}

impl PopupLauncher {
    /// Shows or hides the popup: signals the running popup process, or starts one.
    fn toggle(&mut self, anchor: Option<(f64, f64)>) {
        let _ = std::fs::write(anchor_file(), anchor.map(|(x, y)| format!("{x},{y}")).unwrap_or_default());
        allow_foreground();
        let name = toggle_event_name(self.port);
        let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
        if !h.is_null() {
            unsafe {
                SetEvent(h);
                CloseHandle(h);
            }
            return;
        }
        if let Some(c) = self.child.as_mut() {
            let _ = c.try_wait();
        }
        use std::os::windows::process::CommandExt;
        if let Ok(exe) = std::env::current_exe() {
            self.child = std::process::Command::new(exe)
                .args(["ui", "--port", &self.port.to_string()])
                .creation_flags(0x0800_0000) // no console window
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok();
        }
    }

    fn close(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
        }
    }
}

pub fn run_tray(shared: Arc<Shared>) -> ! {
    let event_loop = EventLoopBuilder::<TrayEvent>::with_user_event().build();
    {
        let p = event_loop.create_proxy();
        TrayIconEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(TrayEvent::Tray(e));
        }));
        let p = event_loop.create_proxy();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            let _ = p.send_event(TrayEvent::Menu(e));
        })));
        let p = event_loop.create_proxy();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state == HotKeyState::Pressed {
                let _ = p.send_event(TrayEvent::Toggle);
            }
        }));
    }
    let _ = TRAY_PROXY.set(Mutex::new(event_loop.create_proxy()));

    let menu = Menu::new();
    let m_open = MenuItem::new("Open Sentio", true, None);
    let m_dash = MenuItem::new("Dashboard", true, None);
    let m_settings = MenuItem::new("Settings", true, None);
    let m_quit = MenuItem::new("Quit Sentio", true, None);
    let _ = menu.append_items(&[&m_open, &m_dash, &m_settings, &PredefinedMenuItem::separator(), &m_quit]);
    let (id_open, id_dash, id_settings, id_quit) = (m_open.id().clone(), m_dash.id().clone(), m_settings.id().clone(), m_quit.id().clone());
    let mut menu_slot = Some(menu);

    let port = shared.port;
    let mut launcher = PopupLauncher { port, child: None };
    let mut tray: Option<TrayIcon> = None;
    let mut hotkeys: Option<GlobalHotKeyManager> = None;
    let mut hotkey_text = String::new();
    let mut hotkey: Option<HotKey> = None;
    let mut state = String::new();
    let mut tip = String::new();
    let mut light = taskbar_is_light();
    let mut light_checked = Instant::now();
    let mut flash_until: Option<Instant> = None;
    let mut flash_on = false;

    event_loop.run(move |event, _target, control_flow| {
        let flashing = flash_until.map(|t| Instant::now() < t).unwrap_or(false);
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(if flashing { 450 } else { 1000 }));

        match event {
            Event::NewEvents(StartCause::Init) => {
                state = shared.current().headline.state.to_string();
                let mut b = TrayIconBuilder::new().with_tooltip("Sentio").with_menu_on_left_click(false);
                if let Some(m) = menu_slot.take() {
                    b = b.with_menu(Box::new(m));
                }
                if let Some(i) = load_icon(&state, light) {
                    b = b.with_icon(i);
                }
                tray = b.build().ok();
                if let Ok(mgr) = GlobalHotKeyManager::new() {
                    hotkey_text = shared.cfg().ui.hotkey;
                    hotkey = register_hotkey(&shared, &mgr, &hotkey_text);
                    hotkeys = Some(mgr);
                }
            }
            Event::UserEvent(TrayEvent::Tray(TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, rect, .. })) => {
                let cx = rect.position.x + rect.size.width as f64 / 2.0;
                launcher.toggle(Some((cx, rect.position.y)));
            }
            Event::UserEvent(TrayEvent::Toggle) => launcher.toggle(None),
            Event::UserEvent(TrayEvent::Menu(e)) => {
                if e.id == id_open {
                    launcher.toggle(None);
                } else if e.id == id_dash {
                    crate::open_browser(&format!("http://127.0.0.1:{port}/"));
                } else if e.id == id_settings {
                    crate::open_browser(&format!("http://127.0.0.1:{port}/settings"));
                } else if e.id == id_quit {
                    launcher.close();
                    shared.quit.store(true, Ordering::Relaxed);
                    shared.touch();
                    tray = None;
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(1200));
                        std::process::exit(0);
                    });
                }
            }
            _ => {}
        }

        // ---- state colour, tooltip and flashing, at most once a second
        if light_checked.elapsed() > Duration::from_secs(30) {
            light = taskbar_is_light();
            light_checked = Instant::now();
        }
        let snap = shared.current();
        let new_state = snap.headline.state.to_string();
        if let Some(t) = &tray {
            if new_state != state {
                if new_state == "critical" && shared.cfg().ui.flash_critical {
                    flash_until = Some(Instant::now() + Duration::from_secs(8));
                }
                state = new_state;
                let _ = t.set_icon(load_icon(&state, light));
            }
            if flash_until.map(|f| Instant::now() < f).unwrap_or(false) {
                flash_on = !flash_on;
                let _ = t.set_icon(load_icon(if flash_on { "idle" } else { &state }, light));
            } else if flash_until.take().is_some() {
                let _ = t.set_icon(load_icon(&state, light));
            }
            let mut new_tip = format!("Sentio · {}\n{}", state, snap.headline.text);
            if new_tip.chars().count() > 120 {
                new_tip = new_tip.chars().take(119).collect::<String>() + "…";
            }
            if new_tip != tip {
                tip = new_tip;
                let _ = t.set_tooltip(Some(&tip));
            }
        }
        // A shortcut changed in Settings applies at once.
        if let Some(mgr) = &hotkeys {
            let wanted = shared.cfg().ui.hotkey;
            if wanted != hotkey_text {
                if let Some(old) = hotkey.take() {
                    let _ = mgr.unregister(old);
                }
                hotkey_text = wanted;
                hotkey = register_hotkey(&shared, mgr, &hotkey_text);
            }
        }
        if shared.quit.load(Ordering::Relaxed) {
            launcher.close();
            *control_flow = ControlFlow::Exit;
        }
    })
}

// ================================================================== popup (own process)

enum UiEvent {
    Toggle,
    Ipc(String),
}

struct Popup {
    window: Window,
    visible: bool,
    focused_once: bool,
    shown_at: Instant,
    hidden_at: Option<Instant>,
    height: f64,
    anchor: Option<(f64, f64)>,
}

fn read_anchor() -> Option<(f64, f64)> {
    let s = std::fs::read_to_string(anchor_file()).ok()?;
    let (x, y) = s.trim().split_once(',')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

/// The desktop area not covered by the taskbar, in physical pixels.
fn work_area() -> (f64, f64, f64, f64) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};
    let mut r = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as *mut _, 0) };
    (r.left as f64, r.top as f64, r.right as f64, r.bottom as f64)
}

fn round_corners(window: &Window) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
    let pref = DWMWCP_ROUND;
    unsafe {
        DwmSetWindowAttribute(window.hwnd() as _, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const _ as *const _, 4);
    }
}

/// The popup appears and goes at once; the system's own fade reads as a blink.
fn no_transitions(window: &Window) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
    let on: i32 = 1;
    unsafe {
        DwmSetWindowAttribute(window.hwnd() as _, DWMWA_TRANSITIONS_FORCEDISABLED as u32, &on as *const _ as *const _, 4);
    }
}

/// The acrylic backdrop takes its light or dark look from the window, not from the page.
fn set_dark(window: &Window, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    let on: i32 = dark.into();
    unsafe {
        DwmSetWindowAttribute(window.hwnd() as _, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &on as *const _ as *const _, 4);
    }
}

/// Above the tray icon when opened from it, else bottom-right; always inside the work area.
fn place(p: &mut Popup) {
    let scale = p.window.scale_factor();
    let (l, t, r, b) = work_area();
    let w = POPUP_W * scale;
    let h = (p.height * scale).min((b - t - 24.0).max(240.0));
    let margin = 12.0 * scale;
    let (x, y) = match p.anchor {
        Some((cx, ty)) => ((cx - w / 2.0).clamp(l + margin, r - w - margin), if ty < t + 1.0 { t + margin } else { b - h - margin }),
        None => (r - w - margin, b - h - margin),
    };
    // Size and position in one call: sizing and then moving shows the window halfway,
    // which reads as a shake.
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
    let (outer, inner) = (p.window.outer_size(), p.window.inner_size());
    let frame_w = outer.width.saturating_sub(inner.width) as f64;
    let frame_h = outer.height.saturating_sub(inner.height) as f64;
    unsafe {
        SetWindowPos(p.window.hwnd() as _, std::ptr::null_mut(), x.round() as i32, y.round() as i32, (w + frame_w).round() as i32, (h + frame_h).round() as i32, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

pub fn run_popup(port: u16) -> ! {
    // One popup process per service: if one is already running, just toggle it.
    let name = toggle_event_name(port);
    let existing = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
    if !existing.is_null() {
        unsafe {
            SetEvent(existing);
            CloseHandle(existing);
        }
        std::process::exit(0);
    }
    let event: HANDLE = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };

    let event_loop = EventLoopBuilder::<UiEvent>::with_user_event().build();
    {
        let p = event_loop.create_proxy();
        let ev = event as usize;
        std::thread::spawn(move || loop {
            if unsafe { WaitForSingleObject(ev as HANDLE, INFINITE) } != 0 {
                break;
            }
            if p.send_event(UiEvent::Toggle).is_err() {
                break;
            }
        });
    }
    let ipc = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Sentio")
        .with_decorations(false)
        .with_transparent(true)
        // Without this the window keeps unpainted white behind part of the page. To DWM,
        // black painted this way is see-through, so the acrylic shows evenly.
        .with_background_color((0, 0, 0, 255))
        .with_resizable(false)
        .with_always_on_top(true)
        .with_skip_taskbar(true)
        .with_visible(false)
        .with_inner_size(LogicalSize::new(POPUP_W, 560.0))
        .build(&event_loop)
        .expect("popup window");
    round_corners(&window);
    no_transitions(&window);
    set_dark(&window, true);
    let _ = window_vibrancy::apply_acrylic(&window, Some((14, 12, 28, 110)));
    // WebView2 keeps its profile under %USERPROFILE%\.sentio, not next to the exe,
    // so a portable folder stays two files.
    let mut ctx = wry::WebContext::new(Some(crate::store::data_dir().join("webview")));
    let webview = wry::WebViewBuilder::new_with_web_context(&mut ctx)
        .with_url(format!("http://127.0.0.1:{port}/popup"))
        .with_transparent(true)
        .with_background_color((0, 0, 0, 0))
        .with_ipc_handler(move |req| {
            let _ = ipc.send_event(UiEvent::Ipc(req.body().to_string()));
        })
        .build(&window)
        .expect("webview");

    let mut p = Popup { window, visible: false, focused_once: false, shown_at: Instant::now(), hidden_at: None, height: 560.0, anchor: read_anchor() };

    let show = |p: &mut Popup, wv: &wry::WebView| {
        p.anchor = read_anchor();
        place(p);
        p.window.set_visible(true);
        p.window.set_focus();
        p.visible = true;
        p.focused_once = false;
        p.shown_at = Instant::now();
        p.hidden_at = None;
        let _ = wv.evaluate_script("window.sentioOpened && window.sentioOpened()");
    };
    let hide = |p: &mut Popup, wv: &wry::WebView| {
        if p.visible {
            let _ = wv.evaluate_script("window.sentioClosed && window.sentioClosed()");
            p.window.set_visible(false);
            p.visible = false;
            p.hidden_at = Some(Instant::now());
        }
    };
    // Shown once the page has drawn, so it never appears as an empty pane. Should the
    // page not answer, show it anyway.
    let mut pending = Some(Instant::now() + Duration::from_secs(4));

    event_loop.run(move |event, _target, control_flow| {
        match event {
            // Asked again while still loading: it is about to show.
            Event::UserEvent(UiEvent::Toggle) if pending.is_some() => {}
            Event::UserEvent(UiEvent::Toggle) => {
                // Clicking the tray icon while the popup is open first blurs it; that
                // click means "close", so don't reopen right after.
                let just_hidden = p.hidden_at.map(|t| t.elapsed() < Duration::from_millis(350)).unwrap_or(false);
                if p.visible {
                    hide(&mut p, &webview);
                } else if !just_hidden {
                    show(&mut p, &webview);
                }
            }
            Event::UserEvent(UiEvent::Ipc(msg)) => {
                let (cmd, arg) = msg.split_once(':').unwrap_or((msg.as_str(), ""));
                match cmd {
                    "close" => hide(&mut p, &webview),
                    // The acrylic behind the page follows light and dark themes.
                    "theme" => {
                        let tint = if arg == "day" { (236, 236, 245, 150) } else { (14, 12, 28, 110) };
                        set_dark(&p.window, arg != "day");
                        let _ = window_vibrancy::apply_acrylic(&p.window, Some(tint));
                    }
                    "dashboard" => {
                        hide(&mut p, &webview);
                        crate::open_browser(&format!("http://127.0.0.1:{port}/{}", arg.trim_start_matches('/')));
                    }
                    "settings" => {
                        hide(&mut p, &webview);
                        crate::open_browser(&format!("http://127.0.0.1:{port}/settings"));
                    }
                    "height" => {
                        if let Ok(h) = arg.parse::<f64>() {
                            p.height = h.clamp(240.0, 900.0);
                            place(&mut p);
                        }
                    }
                    "ready" if pending.take().is_some() => show(&mut p, &webview),
                    _ => {}
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => hide(&mut p, &webview),
            _ => {}
        }
        if pending.is_some_and(|t| Instant::now() >= t) {
            pending = None;
            show(&mut p, &webview);
        }
        // Close on leaving the popup. The window's focus events cannot tell: they also fire
        // when keyboard focus moves into the web view. Only a popup that was in front
        // closes; one that Windows kept in the background would otherwise vanish at once.
        if p.visible {
            let front = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
            if front == p.window.hwnd() as _ {
                p.focused_once = true;
            } else if p.focused_once && !front.is_null() {
                hide(&mut p, &webview);
            }
        }
        if !p.visible && pending.is_none() && p.hidden_at.map(|t| t.elapsed() > KEEP_WARM).unwrap_or(false) {
            std::process::exit(0); // frees the WebView2 runtime and this process
        }
        let tick = if p.visible || pending.is_some() { 100 } else { 2000 };
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(tick));
    })
}

#[cfg(test)]
mod tests {
	use super::hotkey_problem;

	#[test]
	fn shortcuts() {
		for ok in ["", "Ctrl+Alt+S", "Win+Shift+1", "F9"] {
			assert!(hotkey_problem(ok).is_none(), "{ok}");
		}
		for bad in ["Ctrl+Banana", "S", "Shift+S"] {
			assert!(hotkey_problem(bad).is_some(), "{bad}");
		}
	}
}
