//! The tray: the notification-area icon whose core shows the machine's state, its
//! menu, and the global shortcut. The popup it opens is in `popup.rs`.

use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::engine::Shared;
use crate::popup::{self, Anchor};
use crate::widget;
use windows_sys::Win32::Foundation::RECT;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Lets the service take the foreground for the popup (Windows only lets the process
/// that received the last input do that).
pub fn allow_foreground() {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX) };
}

// ================================================================== tray (service)

enum TrayEvent {
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    Toggle,
    /// The widget, given by its window and place, wants the popup.
    Widget(widget::Want, isize, RECT),
    /// Something the icon, the menu or the widget goes by has changed.
    Look,
}

static TRAY_PROXY: OnceLock<Mutex<EventLoopProxy<TrayEvent>>> = OnceLock::new();

/// Opens or closes the popup from another thread (`sentio popup`, Start Menu). False
/// when the tray is not running.
pub fn toggle_popup() -> bool {
    TRAY_PROXY.get().map(|p| p.lock().unwrap().send_event(TrayEvent::Toggle).is_ok()).unwrap_or(false)
}

/// Opens or closes the popup next to the widget, which lives on another thread.
pub fn popup_for_widget(want: widget::Want, hwnd: isize, rect: RECT) {
    if let Some(p) = TRAY_PROXY.get() {
        let _ = p.lock().unwrap().send_event(TrayEvent::Widget(want, hwnd, rect));
    }
}

/// Has the tray look at the settings and the machine's state again.
pub fn poke() {
    if let Some(p) = TRAY_PROXY.get() {
        let _ = p.lock().unwrap().send_event(TrayEvent::Look);
    }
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
pub fn taskbar_is_light() -> bool {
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
    let m_widget = CheckMenuItem::new("Show widget", true, shared.cfg().widget.enabled, None);
    let m_quit = MenuItem::new("Quit Sentio", true, None);
    let _ = menu.append_items(&[&m_open, &m_dash, &m_settings, &m_widget, &PredefinedMenuItem::separator(), &m_quit]);
    let (id_open, id_dash, id_settings, id_widget, id_quit) =
        (m_open.id().clone(), m_dash.id().clone(), m_settings.id().clone(), m_widget.id().clone(), m_quit.id().clone());
    let mut menu_slot = Some(menu);

    let port = shared.port;
    // Whether the popup was up when the mouse went down on the icon.
    let mut was_open = false;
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
            Event::UserEvent(TrayEvent::Tray(TrayIconEvent::Click { button: MouseButton::Left, button_state, rect, .. })) => {
                if button_state == MouseButtonState::Down {
                    was_open = popup::is_open();
                } else if std::mem::take(&mut was_open) {
                    popup::close();
                } else {
                    let cx = rect.position.x + rect.size.width as f64 / 2.0;
                    popup::show(&shared, Anchor::Tray(cx, rect.position.y), None);
                }
            }
            Event::UserEvent(TrayEvent::Toggle) => {
                if !popup::close() {
                    popup::show(&shared, Anchor::Corner, None);
                }
            }
            Event::UserEvent(TrayEvent::Widget(want, hwnd, rect)) => widget::open_popup(&shared, want, hwnd, rect),
            Event::UserEvent(TrayEvent::Menu(e)) => {
                if e.id == id_open {
                    popup::show(&shared, Anchor::Corner, None);
                } else if e.id == id_dash {
                    crate::open_browser(&format!("http://127.0.0.1:{port}/"));
                } else if e.id == id_settings {
                    crate::open_browser(&format!("http://127.0.0.1:{port}/settings"));
                } else if e.id == id_widget {
                    let mut c = shared.cfg();
                    c.widget.enabled = !c.widget.enabled;
                    shared.set_cfg(c);
                } else if e.id == id_quit {
                    popup::close();
                    shared.stop();
                    tray = None;
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(1200));
                        std::process::exit(0);
                    });
                }
            }
            Event::UserEvent(TrayEvent::Look) | Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {}
            // Everything else the loop turns for, down to each mouse message, changes nothing here.
            _ => return,
        }

        // ---- state colour, tooltip and flashing
        if light_checked.elapsed() > Duration::from_secs(30) {
            light = taskbar_is_light();
            light_checked = Instant::now();
        }
        let (snap, cfg) = (shared.current(), shared.cfg());
        let new_state = snap.headline.state.to_string();
        if let Some(t) = &tray {
            if new_state != state {
                if new_state == "critical" && cfg.ui.flash_critical {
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
        // Nothing to do until something happens, except while the icon flashes.
        *control_flow = if flash_until.is_some() { ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(450)) } else { ControlFlow::Wait };
        widget::look(&shared);
        let shown = cfg.widget.enabled;
        if m_widget.is_checked() != shown {
            m_widget.set_checked(shown);
        }
        // A shortcut changed in Settings applies at once.
        if let Some(mgr) = &hotkeys {
            let wanted = cfg.ui.hotkey;
            if wanted != hotkey_text {
                if let Some(old) = hotkey.take() {
                    let _ = mgr.unregister(old);
                }
                hotkey_text = wanted;
                hotkey = register_hotkey(&shared, mgr, &hotkey_text);
            }
        }
        if shared.quit.load(Ordering::Relaxed) {
            popup::close();
            *control_flow = ControlFlow::Exit;
        }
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
