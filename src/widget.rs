//! The floating widget: a small always-visible reading that can sit anywhere, the taskbar
//! included. `look.rs` has its designs; this is its window. It redraws only when something it
//! shows has changed, and needs only the machine's own numbers, not its processes, so it
//! costs next to nothing.
//!
//! On the taskbar it is a window *owned by* the taskbar: Windows then keeps it above the
//! taskbar at all times, even while Start is open, so it never blinks. That also ties the
//! input of the two threads together, so the widget has a thread of its own, on which
//! nothing slow happens; the popup opens on the tray's.

use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Once, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::config::WidgetConfig;
use crate::desktop::taskbar_is_light;
use crate::engine::Shared;
use crate::paint::*;
use crate::popup::{self, Anchor, Side};

mod look;
use look::{compose, draw, fit, read, turn, Dial, Mood, Reading, Spec, BASE};
pub use look::{preview, View, DESIGNS};

const T_HOVER: usize = 1;
const T_SAVE: usize = 2;
const T_RAISE: usize = 3;
const T_FRAME: usize = 4;
const T_WATCH: usize = 5;
const WM_DATA: u32 = WM_APP + 1;
const WM_LOOK: u32 = WM_APP + 2;

/// How long a window must fill the screen before the widget makes way: some do for a moment.
const FULL_FOR: Duration = Duration::from_millis(900);
/// Changes the widget's level and nothing else, the taskbar's included.
const LEVEL_ONLY: u32 = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;

/// The widget's window, for `nudge`; 0 without one.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The widget's thread, for `look`; 0 until it runs.
static THREAD: AtomicU32 = AtomicU32::new(0);

/// New data is in. Called from the sampling thread.
pub fn nudge() {
    let hwnd = WINDOW.load(Ordering::Relaxed);
    if hwnd != 0 {
        unsafe { PostMessageW(hwnd as HWND, WM_DATA, 0, 0) };
    }
}

// ================================================================== where it is

fn width(r: &RECT) -> i32 {
    r.right - r.left
}
fn height(r: &RECT) -> i32 {
    r.bottom - r.top
}
fn inside(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

#[derive(Clone, Copy)]
struct Screen {
    all: RECT,
    work: RECT,
    /// The strip of screen the taskbar occupies when shown.
    taskbar: Option<RECT>,
    /// The taskbar's window, or null.
    bar: HWND,
    dpi: f32,
}

fn taskbars() -> impl Iterator<Item = HWND> {
    let main = unsafe { FindWindowW(wide("Shell_TrayWnd").as_ptr(), null()) };
    let class = wide("Shell_SecondaryTrayWnd");
    let mut last: HWND = null_mut();
    std::iter::once(main)
        .chain(std::iter::from_fn(move || {
            last = unsafe { FindWindowExW(null_mut(), last, class.as_ptr(), null()) };
            (!last.is_null()).then_some(last)
        }))
        .filter(|h| !h.is_null())
}

fn screen_at(x: i32, y: i32) -> Screen {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(monitor, &mut info);
        let (mut dx, mut dy) = (96, 96);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let bar = taskbars().find(|&h| MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) == monitor).unwrap_or(null_mut());
        let mut r: RECT = zeroed();
        let taskbar = (!bar.is_null() && GetWindowRect(bar, &mut r) != 0).then(|| taskbar_band(r, info.rcMonitor, info.rcWork));
        Screen { all: info.rcMonitor, work: info.rcWork, taskbar, bar, dpi: dx.max(96) as f32 / 96.0 }
    }
}

/// Where the taskbar is, or will slide in when it hides itself: against its edge.
fn taskbar_band(bar: RECT, all: RECT, work: RECT) -> RECT {
    if width(&bar) >= height(&bar) {
        let top = bar.top + bar.bottom < all.top + all.bottom;
        // Its window can be taller than what it shows; the work area knows better.
        let taken = if top { work.top - all.top } else { all.bottom - work.bottom };
        let h = if taken > 0 { taken.min(height(&bar)) } else { height(&bar) };
        if top { RECT { bottom: all.top + h, ..all } } else { RECT { top: all.bottom - h, ..all } }
    } else {
        let left = bar.left + bar.right < all.left + all.right;
        let taken = if left { work.left - all.left } else { all.right - work.right };
        let w = if taken > 0 { taken.min(width(&bar)) } else { width(&bar) };
        if left { RECT { right: all.left + w, ..all } } else { RECT { left: all.right - w, ..all } }
    }
}

/// Top-left corner for a widget of `w`×`h`: at its saved corner, or centred across the
/// taskbar when docked there, and always on the screen.
fn corner(cfg: &WidgetConfig, s: &Screen, w: i32, h: i32) -> (i32, i32) {
    let margin = (12.0 * s.dpi) as i32;
    let x = cfg.x.map_or(s.work.right - margin - w, |x| if cfg.from_right { x - w } else { x });
    let y = cfg.y.map_or(s.work.bottom - margin - h, |y| if cfg.from_bottom { y - h } else { y });
    let keep = |v: i32, lo: i32, hi: i32, len: i32| v.min(hi - len).max(lo);
    if let Some(bar) = s.taskbar.filter(|_| cfg.docked) {
        return if width(&bar) >= height(&bar) {
            (keep(x, bar.left, bar.right, w), bar.top + (height(&bar) - h) / 2)
        } else {
            (bar.left + (width(&bar) - w) / 2, keep(y, bar.top, bar.bottom, h))
        };
    }
    (keep(x, s.work.left, s.work.right, w), keep(y, s.work.top, s.work.bottom, h))
}

/// Moves an edge onto a screen edge when it comes close.
fn snap(v: i32, len: i32, lo: i32, hi: i32, near: i32) -> i32 {
    if (v - lo).abs() < near {
        lo
    } else if (v + len - hi).abs() < near {
        hi - len
    } else {
        v
    }
}

// ================================================================== window

#[derive(Clone, Copy, PartialEq)]
enum Grip {
    Move,
    /// Which side is pulled: -1 left or top, 1 right or bottom.
    Side(i32),
    End(i32),
}

struct Drag {
    grip: Grip,
    from: POINT,
    start: RECT,
    size: f64,
    stretch: f64,
    moved: bool,
}

#[derive(PartialEq)]
struct Drawn {
    spec: Spec,
    reading: Reading,
    /// In units, and device pixels per unit.
    size: (f32, f32),
    scale: f32,
}

struct Widget {
    hwnd: HWND,
    born: Instant,
    hook: HWINEVENTHOOK,
    shared: Arc<Shared>,
    /// What is on screen, including a drag that is not saved yet.
    cfg: WidgetConfig,
    /// The settings last seen, to notice changes made elsewhere.
    seen: WidgetConfig,
    app_theme: String,
    decimals: u8,
    light: bool,
    light_checked: Instant,
    probe: Canvas,
    canvas: Option<Canvas>,
    /// The last reading as a picture, what it was drawn from, and the gauges that go on it.
    picture: Option<Canvas>,
    drawn: Option<Drawn>,
    dials: Vec<Dial>,
    mood: Option<Mood>,
    /// Where it was last put, and with what opacity.
    placed: (i32, i32, u8),
    /// Where it belongs. On screen it may still be gliding there.
    rect: RECT,
    glide: (f32, f32),
    motion: Motion,
    clock: Clock,
    /// 0..1 as it appears (or, when leaving, disappears).
    appear: f32,
    leaving: bool,
    lit: f32,
    /// Gauge positions on screen, by resource.
    gauges: Vec<(&'static str, f32)>,
    state: &'static str,
    critical_since: Option<Instant>,
    vertical: bool,
    dpi: f32,
    over: bool,
    /// Clicked: don't open on hover again until the pointer has left.
    hushed: bool,
    drag: Option<Drag>,
    hidden: bool,
    /// The taskbar of the screen it is on, or null.
    bar: HWND,
    /// Since when another window has filled the screen, and whether that counts yet.
    full_since: Option<Instant>,
    full: bool,
    /// Windows would not let it hold on to the taskbar: it needs a new window.
    refused: bool,
}

thread_local! {
    static WIDGET: RefCell<Option<Box<Widget>>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Widget) -> T) -> Option<T> {
    WIDGET.with(|w| w.try_borrow_mut().ok().and_then(|mut w| w.as_mut().map(|w| f(w))))
}

impl Widget {
    /// Brings the window in line with the settings, the numbers and the screen.
    fn refresh(&mut self) {
        let screen = {
            let (x, y) = (self.cfg.x.unwrap_or(0) - self.cfg.from_right as i32, self.cfg.y.unwrap_or(0) - self.cfg.from_bottom as i32);
            screen_at(x, y)
        };
        let mut spec = Spec::new(&self.cfg, &self.app_theme, self.light);
        let docked = screen.taskbar.filter(|_| self.cfg.docked);
        self.bar = screen.bar;
        self.hold();
        if let Some(bar) = &docked {
            spec.dock(height(bar) > width(bar));
        }
        let mut reading = read(&self.shared, &self.cfg, self.decimals, spec.design.has_history());
        // Turning critical: three slow beats, then only the rim stays red.
        if reading.state != self.state {
            self.state = reading.state;
            self.critical_since = (self.motion == Motion::Full && reading.state == "critical").then(Instant::now);
        }
        // Whatever it is elsewhere, on the taskbar it fits the taskbar and leaves it usable.
        let (sw, sh) = (width(&screen.work) as f32, height(&screen.work) as f32);
        let slack = 4.0 * screen.dpi;
        let room = match &docked {
            Some(bar) if height(bar) > width(bar) => (width(bar) as f32 - slack, sh * 0.6),
            Some(bar) => (sw * 0.5, height(bar) as f32 - slack),
            None => (sw * 0.98, sh * 0.98),
        };
        let want = screen.dpi * self.cfg.size as f32 / BASE;
        let (size, scale) = fit(&mut self.probe, &mut spec, &mut reading, want, screen.dpi, room);
        self.vertical = spec.vertical;
        self.dpi = screen.dpi;
        let (w, h) = ((size.0 * scale).ceil() as i32, (size.1 * scale).ceil() as i32);
        let (x, y) = corner(&self.cfg, &screen, w, h);
        self.rect = RECT { left: x, top: y, right: x + w, bottom: y + h };

        let drawn = Drawn { spec, reading, size, scale };
        if self.drawn.as_ref() != Some(&drawn) {
            if self.canvas.as_ref().is_none_or(|c| c.size != (w, h)) {
                (self.canvas, self.picture) = (Canvas::new(w, h), Canvas::new(w, h));
            }
            let Some(picture) = &mut self.picture else { return };
            self.dials = draw(picture, &drawn.spec, &drawn.reading, scale);
            self.drawn = Some(drawn);
            self.mood = None;
        }
        self.frame();
    }

    /// One step of whatever is moving. Reads and measures nothing: between two readings only
    /// the background, the gauges and the place on screen can change.
    fn frame(&mut self) {
        let (Some(drawn), Some(canvas), Some(picture)) = (&self.drawn, &mut self.canvas, &self.picture) else { return };
        self.clock.tick();
        let (answers, glides) = (self.motion >= Motion::Reduced, self.motion == Motion::Full);
        let lit = if self.over && !self.cfg.click_through { 1.0 } else { 0.0 };
        self.clock.ease(&mut self.lit, lit, 0.05, 0.02, answers);
        // Gauges glide to a new value; numbers change at once. Numbers that change several
        // times a second are motion enough.
        let glides = glides && self.shared.current().me.sample_ms >= 500;
        let others = std::mem::take(&mut self.clock.moving);
        let mut gauges = Vec::with_capacity(self.dials.len());
        for dial in &self.dials {
            let mut shown = self.gauges.iter().find(|g| g.0 == dial.id).map_or(0.0, |g| g.1);
            self.clock.ease(&mut shown, dial.level, 0.09, 0.5, glides);
            gauges.push((dial.id, shown));
        }
        self.gauges = gauges;
        let levels: Vec<f32> = self.gauges.iter().map(|g| g.1).collect();
        let gliding = std::mem::replace(&mut self.clock.moving, others);
        let mut mood = Mood { hover: self.lit, pulse: 0.0, critical: drawn.reading.state == "critical" };
        if let Some(since) = self.critical_since {
            let beats = since.elapsed().as_secs_f32() / 1.2;
            if beats < 3.0 {
                mood.pulse = (0.5 - 0.5 * (beats * std::f32::consts::TAU).cos()).clamp(0.0, 1.0);
            } else {
                self.critical_since = None;
            }
        }

        let still = self.drag.is_some() || !answers;
        self.clock.ease(&mut self.glide.0, self.rect.left as f32, 0.05, 0.6, !still);
        self.clock.ease(&mut self.glide.1, self.rect.top as f32, 0.05, 0.6, !still);
        let (from, to) = (self.appear, if self.leaving { 0.0 } else { 1.0 });
        self.clock.ease(&mut self.appear, to, 0.06, 0.02, answers && from != to);
        let opacity = (self.cfg.opacity as f32 * 2.55 * self.appear).round() as u8;
        let placed = (self.glide.0.round() as i32, self.glide.1.round() as i32, opacity);

        let fresh = if self.mood != Some(mood) {
            compose(canvas, picture, (&mut self.dials, &levels), mood, &drawn.spec, drawn.size, drawn.scale);
            self.mood = Some(mood);
            true
        } else {
            turn(canvas, &mut self.dials, &levels, drawn.scale)
        };
        if fresh || placed != self.placed {
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: opacity, AlphaFormat: AC_SRC_ALPHA as u8 };
            let (at, extent, zero) = (POINT { x: placed.0, y: placed.1 }, SIZE { cx: canvas.size.0, cy: canvas.size.1 }, POINT { x: 0, y: 0 });
            unsafe { UpdateLayeredWindow(self.hwnd, null_mut(), &at, &extent, canvas.dc, &zero, 0, &blend, ULW_ALPHA) };
            self.placed = placed;
        }
        unsafe {
            // Only what answers the pointer needs every frame the screen can show.
            let pace = if self.clock.moving { 10 } else if gliding { 20 } else { 33 };
            self.clock.moving |= gliding || self.critical_since.is_some();
            if self.clock.moving {
                SetTimer(self.hwnd, T_FRAME, pace, None);
            } else {
                KillTimer(self.hwnd, T_FRAME);
            }
        }
    }

    /// Tells the sampler what this widget shows.
    fn announce(&self) {
        self.shared.widget_needs(if self.hidden { 0 } else { crate::stats::needs(&self.cfg.metrics) });
    }

    /// Takes on settings changed on the Settings page, in the menu or by the command line.
    fn adopt(&mut self, cfg: WidgetConfig) {
        // Another design comes in softly instead of jumping.
        if (&cfg.design, &cfg.layout) != (&self.cfg.design, &self.cfg.layout) {
            self.appear = self.appear.min(0.25);
        }
        self.seen = cfg.clone();
        self.cfg = cfg;
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let through = WS_EX_TRANSPARENT as isize;
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, if self.cfg.click_through { style | through } else { style & !through });
        }
        self.hold();
        self.raise();
    }

    fn raise(&self) {
        let level = if self.cfg.on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe { SetWindowPos(self.hwnd, level, 0, 0, 0, 0, LEVEL_ONLY) };
    }

    /// Holds on to the taskbar while on it: what the taskbar owns stays above it, whatever
    /// happens. Not while something fills the screen, when the taskbar sinks. True if held.
    ///
    /// While Start is open Windows lifts both to a level of their own, where `GetWindow` finds
    /// no owner; setting it again there would undo it for good. So this asks for the stored one.
    fn hold(&mut self) -> bool {
        let owner = if self.cfg.docked && self.cfg.on_top && !self.full { self.bar as isize } else { 0 };
        unsafe {
            if GetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT) != owner {
                SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, owner);
                self.raise();
                self.refused = GetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT) != owner && IsWindow(self.bar) != 0;
            }
            owner != 0 && !self.refused
        }
    }

    /// Saves a new place, size or menu choice without touching any other setting.
    fn save(&mut self) {
        unsafe { KillTimer(self.hwnd, T_SAVE) };
        let mut c = self.shared.cfg();
        c.widget = self.cfg.clone();
        let saved = self.shared.set_cfg(c).widget;
        self.seen = saved.clone();
        self.cfg = saved;
    }

    /// Makes way for a film or a game, and sees to it that the taskbar stays below.
    fn settle(&mut self) {
        self.full_since = if full_screen_on(&self.rect, self.bar) { self.full_since.or_else(|| Some(Instant::now())) } else { None };
        self.full = self.full_since.is_some_and(|t| t.elapsed() >= FULL_FOR);
        let hide = self.cfg.hide_fullscreen && self.full;
        if hide != self.hidden {
            self.hidden = hide;
            unsafe { ShowWindow(self.hwnd, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE }) };
            self.announce();
            if !hide {
                self.refresh();
            }
        }
        if hide || self.hold() || !self.cfg.on_top || !self.cfg.docked {
            return;
        }
        // Not held: go back on top of the taskbar, and only of it, so menus and other
        // programs' windows are never covered.
        let bars: Vec<HWND> = taskbars().collect();
        let mut above = self.hwnd;
        for _ in 0..200 {
            above = unsafe { GetWindow(above, GW_HWNDPREV) };
            if above.is_null() {
                break;
            }
            if bars.contains(&above) {
                self.raise();
                break;
            }
        }
    }

    /// Which part of the widget (window coordinates) the pointer holds.
    fn grip(&self, x: i32, y: i32) -> Option<Grip> {
        if self.cfg.locked {
            return None;
        }
        let (w, h) = (width(&self.rect), height(&self.rect));
        let near = ((5.0 * self.dpi) as i32).min(w.min(h) / 5).max(2);
        let side = |v: i32, len: i32| if v < near { Some(-1) } else if v >= len - near { Some(1) } else { None };
        let (long, short) = if self.vertical { (side(y, h), side(x, w)) } else { (side(x, w), side(y, h)) };
        if self.cfg.design == "mark" {
            return Some(long.or(short).map_or(Grip::Move, Grip::Side));
        }
        // Pulling an end makes it longer, pulling a side makes it bigger.
        Some(match (long, short) {
            (_, Some(s)) if !self.cfg.docked => Grip::Side(s),
            (Some(e), _) => Grip::End(e),
            _ => Grip::Move,
        })
    }

    fn press(&mut self, x: i32, y: i32) {
        let mut from = POINT { x, y };
        unsafe {
            ClientToScreen(self.hwnd, &mut from);
            KillTimer(self.hwnd, T_HOVER);
            SetCapture(self.hwnd);
        }
        let grip = self.grip(x, y).unwrap_or(Grip::Move);
        self.drag = Some(Drag { grip, from, start: self.rect, size: self.cfg.size, stretch: self.cfg.stretch, moved: false });
    }

    /// The pointer moved with the button down.
    fn pull(&mut self) {
        let Some(d) = &mut self.drag else { return };
        let mut p: POINT = unsafe { zeroed() };
        unsafe { GetCursorPos(&mut p) };
        let slack = (4.0 * self.dpi) as i32;
        if !d.moved && ((p.x - d.from.x).abs().max((p.y - d.from.y).abs()) < slack || self.cfg.locked) {
            return;
        }
        d.moved = true;
        let (start, from, grip) = (d.start, d.from, d.grip);
        let (size, stretch) = (d.size, d.stretch);
        match grip {
            Grip::Move => {
                let s = screen_at(p.x, p.y);
                let c = &mut self.cfg;
                let was = c.docked;
                c.docked = c.on_top && c.over_taskbar && s.taskbar.is_some_and(|b| inside(&b, p.x, p.y));
                (c.from_right, c.from_bottom) = (false, false);
                // Hold it where it was taken, whatever size it has on this screen.
                let place = |w: &mut Widget| {
                    let share = |at: i32, lo: i32, len: i32| (at - lo) as f32 / len.max(1) as f32;
                    let (ww, hh) = (width(&w.rect), height(&w.rect));
                    let mut x = p.x - (share(from.x, start.left, width(&start)) * ww as f32) as i32;
                    let mut y = p.y - (share(from.y, start.top, height(&start)) * hh as f32) as i32;
                    if w.cfg.snap {
                        let near = (10.0 * s.dpi) as i32;
                        x = snap(x, ww, s.work.left, s.work.right, near);
                        y = snap(y, hh, s.work.top, s.work.bottom, near);
                    }
                    // The saved corner also says which screen it is on.
                    w.cfg.x = Some(x.clamp(s.all.left, s.all.right - 1));
                    w.cfg.y = Some(y.clamp(s.all.top, s.all.bottom - 1));
                };
                place(self);
                self.refresh();
                if was != self.cfg.docked {
                    place(self);
                    self.refresh();
                }
            }
            Grip::Side(way) | Grip::End(way) => {
                let end = matches!(grip, Grip::End(_));
                let sideways = end != self.vertical;
                let (len, by) = if sideways { (width(&start), p.x - from.x) } else { (height(&start), p.y - from.y) };
                let factor = ((len + by * way) as f64 / len.max(1) as f64).max(0.1);
                // The opposite edge stays where it is.
                let c = &mut self.cfg;
                if sideways {
                    c.from_right = way < 0;
                    c.x = Some(if way < 0 { start.right } else { start.left });
                    c.y = Some(if c.from_bottom { start.bottom } else { start.top });
                } else {
                    c.from_bottom = way < 0;
                    c.y = Some(if way < 0 { start.bottom } else { start.top });
                    c.x = Some(if c.from_right { start.right } else { start.left });
                }
                if end {
                    c.stretch = (stretch * factor).clamp(WidgetConfig::STRETCH.0, WidgetConfig::STRETCH.1);
                } else {
                    c.size = (size * factor).clamp(WidgetConfig::SIZE.0, WidgetConfig::SIZE.1);
                }
                self.refresh();
            }
        }
    }

    /// Remembers the nearest corner of the screen, so a widget that changes width stays
    /// against the side it was put on.
    fn drop_here(&mut self) {
        let (cx, cy) = ((self.rect.left + self.rect.right) / 2, (self.rect.top + self.rect.bottom) / 2);
        let s = screen_at(cx, cy);
        let c = &mut self.cfg;
        c.from_right = cx * 2 > s.all.left + s.all.right;
        c.from_bottom = cy * 2 > s.all.top + s.all.bottom;
        c.x = Some(if c.from_right { self.rect.right } else { self.rect.left });
        c.y = Some(if c.from_bottom { self.rect.bottom } else { self.rect.top });
        self.save();
        self.refresh();
    }

    fn resize_by(&mut self, steps: f64) {
        if self.cfg.locked {
            return;
        }
        self.cfg.size = (self.cfg.size + steps * 2.0).clamp(WidgetConfig::SIZE.0, WidgetConfig::SIZE.1);
        self.refresh();
        unsafe { SetTimer(self.hwnd, T_SAVE, 600, None) };
    }
}

/// True when the window in use covers this whole screen (a film, a game, a presentation).
fn full_screen_on(widget: &RECT, bar: HWND) -> bool {
    unsafe {
        let front = GetForegroundWindow();
        let mut r: RECT = zeroed();
        if front.is_null() || GetWindowRect(front, &mut r) == 0 {
            return false;
        }
        let s = screen_at((widget.left + widget.right) / 2, (widget.top + widget.bottom) / 2).all;
        if r.left > s.left || r.top > s.top || r.right < s.right || r.bottom < s.bottom {
            return false;
        }
        // A maximised window covers the screen too when the taskbar hides itself.
        if IsZoomed(front) != 0 && GetWindowLongPtrW(front, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION {
            return false;
        }
        // Nor does anything of Explorer's own, such as the task switcher.
        let (mut its, mut shell) = (0, 0);
        GetWindowThreadProcessId(front, &mut its);
        if !bar.is_null() && GetWindowThreadProcessId(bar, &mut shell) != 0 && its == shell {
            return false;
        }
        let mut name = [0u16; 64];
        let n = GetClassNameW(front, name.as_mut_ptr(), 64).max(0) as usize;
        let name = String::from_utf16_lossy(&name[..n]);
        // the desktop, Start, search and the task switcher
        !["Progman", "WorkerW", "Shell_TrayWnd", "Windows.UI.Core.CoreWindow", "XamlExplorerHostIslandWindow", "ForegroundStaging"].contains(&name.as_str())
    }
}

/// What the widget wants from the popup.
#[derive(Clone, Copy, PartialEq)]
pub enum Want {
    /// The pointer rests on the widget.
    Hover,
    Toggle,
    Open,
    Ask,
}

/// Does it. Runs on the popup's thread; see `desktop::popup_for_widget`.
pub fn open_popup(shared: &Arc<Shared>, want: Want, hwnd: isize, rect: RECT) {
    let beside = Anchor::Beside(rect, Side::parse(&shared.cfg().widget.popup_side));
    if !popup::is_open() {
        popup::show(shared, beside, (want == Want::Hover).then_some(hwnd as HWND));
    } else if want != Want::Hover && !popup::pin() && want == Want::Toggle {
        popup::close();
    }
    if want == Want::Ask {
        popup::ask();
    }
}

/// Does what a click, a middle click or the menu asks for.
fn act(shared: &Arc<Shared>, action: &str, hwnd: HWND, rect: RECT) {
    let page = |p: &str| crate::open_browser(&format!("http://127.0.0.1:{}/{p}", shared.port));
    let popup = |want| crate::desktop::popup_for_widget(want, hwnd as isize, rect);
    match action {
        "popup" => popup(Want::Toggle),
        "ask" => popup(Want::Ask),
        "dashboard" => page(""),
        "settings" => page("settings"),
        "taskmgr" => crate::open_browser("taskmgr.exe"),
        _ => {}
    }
}

const M_OPEN: usize = 1;
const M_DASHBOARD: usize = 2;
const M_HORIZONTAL: usize = 3;
const M_VERTICAL: usize = 4;
const M_LOCK: usize = 5;
const M_SETTINGS: usize = 6;
const M_HIDE: usize = 7;
const M_DESIGN: usize = 100;

/// The right-click menu. Blocks until it closes, so nothing may be borrowed here.
fn menu(hwnd: HWND) {
    let Some((shared, cfg, rect)) = with(|w| (w.shared.clone(), w.cfg.clone(), w.rect)) else { return };
    let picked = unsafe {
        let (menu, designs) = (CreatePopupMenu(), CreatePopupMenu());
        let add = |m, id: usize, text: &str, on: bool| AppendMenuW(m, MF_STRING | if on { MF_CHECKED } else { 0 }, id, wide(text).as_ptr());
        let line = |m| AppendMenuW(m, MF_SEPARATOR, 0, null());
        for (i, (id, name)) in DESIGNS.iter().enumerate() {
            add(designs, M_DESIGN + i, name, cfg.design == *id);
        }
        line(designs);
        add(designs, M_HORIZONTAL, "Horizontal", cfg.layout != "vertical");
        add(designs, M_VERTICAL, "Vertical", cfg.layout == "vertical");
        add(menu, M_OPEN, "Open Sentio", false);
        add(menu, M_DASHBOARD, "Dashboard", false);
        line(menu);
        AppendMenuW(menu, MF_POPUP, designs as usize, wide("Design").as_ptr());
        add(menu, M_LOCK, "Lock in place", cfg.locked);
        add(menu, M_SETTINGS, "Widget settings", false);
        line(menu);
        add(menu, M_HIDE, "Hide widget", false);
        let mut p: POINT = zeroed();
        GetCursorPos(&mut p);
        // Without this the menu would not close when clicking elsewhere.
        SetForegroundWindow(hwnd);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, 0, hwnd, null());
        DestroyMenu(menu);
        picked as usize
    };
    let change = |f: &dyn Fn(&mut WidgetConfig)| {
        with(|w| {
            let mut cfg = w.cfg.clone();
            f(&mut cfg);
            w.adopt(cfg);
            w.save();
            w.refresh();
        });
    };
    match picked {
        M_OPEN => crate::desktop::popup_for_widget(Want::Open, hwnd as isize, rect),
        M_DASHBOARD => act(&shared, "dashboard", hwnd, rect),
        M_SETTINGS => crate::open_browser(&format!("http://127.0.0.1:{}/settings#widget", shared.port)),
        M_HORIZONTAL => change(&|c| c.layout = "horizontal".into()),
        M_VERTICAL => change(&|c| c.layout = "vertical".into()),
        M_LOCK => change(&|c| c.locked = !c.locked),
        M_HIDE => {
            let mut c = shared.cfg();
            c.widget.enabled = false;
            shared.set_cfg(c);
            leave();
        }
        n if n >= M_DESIGN && n < M_DESIGN + DESIGNS.len() => change(&|c| c.design = DESIGNS[n - M_DESIGN].0.into()),
        _ => {}
    }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let at = || ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        // A click must not take the keyboard away from what you are typing in.
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_CLOSE => return 0,
        WM_LBUTTONDOWN => {
            let (x, y) = at();
            with(|w| w.press(x, y));
            return 0;
        }
        WM_MOUSEMOVE => {
            with(|w| {
                if w.drag.is_some() {
                    return w.pull();
                }
                if !w.over {
                    w.over = true;
                    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    unsafe { TrackMouseEvent(&mut track) };
                    if w.cfg.on_hover == "popup" && !w.hushed {
                        unsafe { SetTimer(hwnd, T_HOVER, w.cfg.hover_delay_ms as u32, None) };
                    }
                    w.frame();
                }
            });
            return 0;
        }
        WM_MOUSELEAVE => {
            with(|w| {
                unsafe { KillTimer(hwnd, T_HOVER) };
                (w.over, w.hushed) = (false, false);
                w.frame();
            });
            return 0;
        }
        WM_LBUTTONUP => {
            let click = with(|w| {
                let drag = w.drag.take()?;
                unsafe { ReleaseCapture() };
                w.hushed = true;
                if drag.moved {
                    w.drop_here();
                    return None;
                }
                Some((w.shared.clone(), w.cfg.on_click.clone(), w.rect))
            });
            if let Some(Some((shared, action, rect))) = click {
                act(&shared, &action, hwnd, rect);
            }
            return 0;
        }
        WM_CAPTURECHANGED => {
            // Something else took the mouse in the middle of a drag: keep what there is.
            with(|w| {
                if w.drag.take().is_some_and(|d| d.moved) {
                    w.drop_here();
                }
            });
            return 0;
        }
        WM_MBUTTONUP => {
            if let Some((shared, action, rect)) = with(|w| (w.shared.clone(), w.cfg.on_middle_click.clone(), w.rect)) {
                act(&shared, &action, hwnd, rect);
            }
            return 0;
        }
        WM_RBUTTONUP => {
            with(|w| unsafe {
                w.hushed = true;
                KillTimer(hwnd, T_HOVER);
            });
            menu(hwnd);
            return 0;
        }
        WM_MOUSEWHEEL if wparam & 0x0008 != 0 => {
            // Ctrl + wheel
            let steps = (wparam >> 16) as u16 as i16 as f64 / 120.0;
            with(|w| w.resize_by(steps));
            return 0;
        }
        WM_SETCURSOR => {
            let mut p: POINT = unsafe { zeroed() };
            unsafe {
                GetCursorPos(&mut p);
                ScreenToClient(hwnd, &mut p);
            }
            let cursor = with(|w| match w.grip(p.x, p.y) {
                Some(Grip::Side(_)) if w.vertical || w.cfg.design == "mark" => IDC_SIZEWE,
                Some(Grip::Side(_)) => IDC_SIZENS,
                Some(Grip::End(_)) if w.vertical => IDC_SIZENS,
                Some(Grip::End(_)) => IDC_SIZEWE,
                _ if w.cfg.on_click != "none" => IDC_HAND,
                Some(Grip::Move) => IDC_SIZEALL,
                None => IDC_ARROW,
            });
            unsafe { SetCursor(LoadCursorW(null_mut(), cursor.unwrap_or(IDC_ARROW))) };
            return 1;
        }
        WM_DATA => {
            with(|w| {
                if w.drag.is_none() && !w.hidden {
                    w.refresh();
                }
            });
            return 0;
        }
        WM_TIMER => {
            if wparam == T_WATCH {
                // A film or a page can fill the screen without a word.
                if with(|w| {
                    w.settle();
                    w.refused && w.drag.is_none() && w.born.elapsed() > Duration::from_secs(60)
                }) == Some(true)
                {
                    close();
                    crate::desktop::poke();
                }
                return 0;
            }
            unsafe { KillTimer(hwnd, wparam) };
            match wparam {
                T_FRAME => {
                    if with(|w| {
                        w.frame();
                        w.leaving && !w.clock.moving
                    }) == Some(true)
                    {
                        close();
                    }
                }
                T_SAVE => _ = with(Widget::save),
                T_RAISE => _ = with(Widget::settle),
                T_HOVER => {
                    if let Some(rect) = with(|w| (w.over && !w.hushed && w.drag.is_none()).then_some(w.rect)).flatten() {
                        crate::desktop::popup_for_widget(Want::Hover, hwnd as isize, rect);
                    }
                }
                _ => {}
            }
            return 0;
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => {
            with(|w| {
                w.light = taskbar_is_light();
                w.refresh();
            });
        }
        // Explorer restarted and took the widget along with its taskbar: come back.
        WM_NCDESTROY if forget(hwnd) => crate::desktop::poke(),
        m if m == taskbar_created() => _ = with(Widget::refresh),
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// What Windows tells every window when there is a new taskbar.
fn taskbar_created() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) })
}

/// Lets go of a widget whose window is gone. False when it is not (or no longer) ours.
fn forget(hwnd: HWND) -> bool {
    let ours = |w: &mut Option<Box<Widget>>| if w.as_ref().is_some_and(|w| w.hwnd == hwnd) { w.take() } else { None };
    let Some(w) = WIDGET.with(|w| w.try_borrow_mut().ok().and_then(|mut w| ours(&mut w))) else { return false };
    WINDOW.store(0, Ordering::Relaxed);
    unsafe { UnhookWinEvent(w.hook) };
    true
}

/// Another window came to the front: something may have gone full screen, or stopped being
/// so. Checked at once, and again when Windows has finished.
unsafe extern "system" fn front_changed(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    with(|w| {
        w.settle();
        unsafe { SetTimer(w.hwnd, T_RAISE, 200, None) };
    });
}

/// Called by the tray when settings may have changed. New numbers come by `nudge`.
pub fn look(shared: &Arc<Shared>) {
    static STARTED: Once = Once::new();
    let id = THREAD.load(Ordering::Relaxed);
    if id != 0 {
        unsafe { PostThreadMessageW(id, WM_LOOK, 0, 0) };
    } else if shared.cfg().widget.enabled {
        STARTED.call_once(|| {
            let shared = shared.clone();
            let _ = std::thread::Builder::new().name("widget".into()).stack_size(512 * 1024).spawn(move || run(&shared));
        });
    }
}

/// The widget's thread. Once started it stays, asleep when there is no widget.
fn run(shared: &Arc<Shared>) {
    unsafe {
        let mut msg: MSG = zeroed();
        // Creates the queue that `look` posts to.
        PeekMessageW(&mut msg, null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
        tick(shared);
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.hwnd.is_null() && msg.message == WM_LOOK {
                tick(shared);
            } else {
                DispatchMessageW(&msg);
            }
        }
    }
}

/// Creates, updates or removes the widget to match the settings.
fn tick(shared: &Arc<Shared>) {
    if shared.quit.load(Ordering::Relaxed) {
        return close();
    }
    let cfg = &shared.cfg();
    if !cfg.widget.enabled {
        shared.widget_needs(0);
        leave();
        return;
    }
    if let Some(gone) = with(|w| w.hwnd).filter(|&h| unsafe { IsWindow(h) } == 0) {
        forget(gone);
    }
    if with(|_| ()).is_none() && WIDGET.with(|w| w.try_borrow().is_ok_and(|w| w.is_none())) {
        open(shared, &cfg.widget);
    }
    with(|w| {
        if w.drag.is_some() {
            return;
        }
        let motion = Motion::from(&cfg.ui.motion);
        let mut same = (&w.app_theme, w.decimals, w.motion, w.leaving) == (&cfg.ui.theme, cfg.ui.decimals, motion, false);
        w.app_theme.clone_from(&cfg.ui.theme);
        (w.decimals, w.motion, w.leaving) = (cfg.ui.decimals, motion, false);
        if w.light_checked.elapsed() > Duration::from_secs(10) {
            w.light_checked = Instant::now();
            let light = taskbar_is_light();
            same &= light == std::mem::replace(&mut w.light, light);
        }
        if w.seen != cfg.widget {
            w.adopt(cfg.widget.clone());
            same = false;
        }
        w.settle();
        if !same && !w.hidden {
            w.refresh();
        }
        w.announce();
    });
}

fn open(shared: &Arc<Shared>, cfg: &WidgetConfig) {
    crate::paint::start();
    static ONCE: Once = Once::new();
    let class = wide("SentioWidget");
    ONCE.call_once(|| unsafe {
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(window_proc);
        wc.hInstance = GetModuleHandleW(null());
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
    });
    let Some(probe) = Canvas::new(1, 1) else { return };
    let title = wide("Sentio widget");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    if hwnd.is_null() {
        return;
    }
    let hook = unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(front_changed), 0, 0, WINEVENT_OUTOFCONTEXT) };
    let mut w = Box::new(Widget {
        hwnd,
        born: Instant::now(),
        hook,
        shared: shared.clone(),
        cfg: cfg.clone(),
        seen: cfg.clone(),
        app_theme: shared.cfg().ui.theme,
        decimals: shared.cfg().ui.decimals,
        light: taskbar_is_light(),
        light_checked: Instant::now(),
        probe,
        canvas: None,
        picture: None,
        drawn: None,
        dials: Vec::new(),
        mood: None,
        placed: (0, 0, 0),
        rect: RECT { left: 0, top: 0, right: 0, bottom: 0 },
        glide: (0.0, 0.0),
        motion: Motion::Off,
        clock: Clock::new(),
        appear: 0.0,
        leaving: false,
        lit: 0.0,
        gauges: Vec::new(),
        state: "",
        critical_since: None,
        vertical: false,
        dpi: 1.0,
        over: false,
        hushed: false,
        drag: None,
        hidden: false,
        bar: null_mut(),
        full_since: None,
        full: false,
        refused: false,
    });
    w.adopt(cfg.clone());
    // Finds its place without motion, then rises into it.
    w.refresh();
    w.motion = Motion::from(&shared.cfg().ui.motion);
    if w.motion != Motion::Off {
        (w.appear, w.glide.1) = (0.0, w.glide.1 + 10.0 * w.dpi);
        w.gauges.clear();
    }
    w.refresh();
    WIDGET.with(|slot| *slot.borrow_mut() = Some(w));
    WINDOW.store(hwnd as isize, Ordering::Relaxed);
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, T_WATCH, 1000, None);
    }
}

/// Fades out, then goes.
fn leave() {
    let gone = with(|w| {
        w.leaving = true;
        w.frame();
        !w.clock.moving
    });
    if gone == Some(true) {
        close();
    }
}

fn close() {
    let Some(w) = WIDGET.with(|w| w.try_borrow_mut().ok().and_then(|mut w| w.take())) else { return };
    WINDOW.store(0, Ordering::Relaxed);
    unsafe {
        if GetCapture() == w.hwnd {
            ReleaseCapture();
        }
        UnhookWinEvent(w.hook);
        DestroyWindow(w.hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_on_its_screen_and_side() {
        let all = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let work = RECT { bottom: 1032, ..all };
        let bar = taskbar_band(RECT { left: 0, top: 1032, right: 1920, bottom: 1080 }, all, work);
        let s = Screen { all, work, taskbar: Some(bar), bar: null_mut(), dpi: 1.0 };
        let mut c = WidgetConfig::default();
        assert_eq!(corner(&c, &s, 200, 28), (1708, 992)); // never placed: above the clock
        (c.x, c.y, c.from_right, c.from_bottom) = (Some(1900), Some(500), true, false);
        assert_eq!(corner(&c, &s, 200, 28), (1700, 500));
        assert_eq!(corner(&c, &s, 300, 28), (1600, 500)); // grows away from its side
        c.docked = true;
        assert_eq!(corner(&c, &s, 200, 28), (1700, 1042)); // centred on the taskbar
        (c.docked, c.x, c.y) = (false, Some(5000), Some(5000));
        assert_eq!(corner(&c, &s, 200, 28), (1720, 1004)); // a screen that is gone
        // a taskbar that hides itself leaves no gap in the work area
        assert_eq!(taskbar_band(RECT { left: 0, top: 1078, right: 1920, bottom: 1126 }, all, all).top, 1032);
        assert_eq!(snap(6, 200, 0, 1920, 10), 0);
        assert_eq!(snap(1715, 200, 0, 1920, 10), 1720);
    }
}
