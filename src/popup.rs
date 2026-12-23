//! The popup: a native window over Windows' acrylic, drawn with GDI+. It lives in the
//! tray thread and exists only while it is open, so it costs a few megabytes and nothing
//! at all once closed. Every section has one fixed size, so nothing moves under the pointer.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
// GDI+ has a constant named `Ok`; this keeps the word meaning success.
use std::result::Result::Ok;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Graphics::GdiPlus::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::engine::Shared;
use crate::model::{bytes, Mode};
use crate::paint::*;
use crate::stats::{self, Stat, Value as Shown};

const W: f32 = 400.0;
// Parts that `Canvas::keep` holds on to.
const SLOT_MARK: usize = 0;
const SLOT_ASK: usize = 1;
const SLOT_CARD: usize = 2;
const SLOT_TILES: usize = 3;

const PAD: f32 = 16.0;
const INNER: f32 = W - 2.0 * PAD;
/// Where the tiles start, and the gap between sections.
const TOP: f32 = 82.0;
const GAP: f32 = 12.0;
/// One app in the list, and how many show without scrolling when there is room.
const ROW: f32 = 37.0;
const ROWS: usize = 5;
const CARD: f32 = 150.0;
const T_REFRESH: usize = 1;
const T_HOVER: usize = 2;
const T_FRAME: usize = 3;
const WM_ANSWER: u32 = WM_APP + 1;
const WM_DATA: u32 = WM_APP + 2;

/// The popup's window, for `nudge`; 0 without one.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// New data is in. Called from the sampling thread.
pub fn nudge() {
    let hwnd = WINDOW.load(Ordering::Relaxed);
    if hwnd != 0 {
        unsafe { PostMessageW(hwnd as HWND, WM_DATA, 0, 0) };
    }
}

// ================================================================== state

#[derive(Clone, PartialEq)]
enum Hit {
    Dashboard,
    Settings,
    Finding,
    Mode(Mode),
    Tile(&'static str),
    More(&'static str),
    Row(String),
    /// Scrolls the AI's text on.
    ReadOn,
    Ask,
}

enum Card {
    /// The last automatic insight, or a hint.
    Default,
    NoCredentials,
    Looking(String),
    Insight { auto: bool, at: u64, severity: String, headline: String, points: Vec<String>, actions: Vec<String> },
    Error(String),
}

/// What a worker thread brought back from the AI, and for which question.
static ANSWER: Mutex<Option<(u64, Result<Value, String>)>> = Mutex::new(None);

/// A run of text in the AI's card, placed once and drawn every frame.
struct Run {
    /// Empty for a bullet.
    text: String,
    x: f32,
    y: f32,
    face: Face,
    px: f32,
    ink: Ink,
}

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    /// What should be noticed: headlines and figures.
    Strong,
    Body,
    Accent,
}

/// The card's text as laid out: what it was made from, its runs and its height.
type Laid = (Vec<(String, u8)>, String, Vec<Run>, f32);

struct Ui {
    hwnd: HWND,
    shared: Arc<Shared>,
    canvas: Option<Canvas>,
    scale: f32,
    size: (i32, i32),
    theme_name: String,
    theme: Theme,
    mode: Mode,
    tab: Option<&'static str>,
    seq: u64,
    view: Value,
    /// The chosen tiles, what each reads and the small print under it.
    stats: Vec<&'static Stat>,
    values: Vec<(Shown, [String; 2])>,
    /// The tile clicked last, when several belong to one list.
    picked: &'static str,
    /// Height of the app list, settled as the popup opens.
    list_h: f32,
    laid: Option<Laid>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
    focus: Option<usize>,
    pointer: Option<(i32, i32)>,
    card: Card,
    /// A card the user asked for is not replaced by automatic ones.
    manual: bool,
    asked: String,
    ticket: u64,
    list_scroll: f32,
    card_scroll: f32,
    page_scroll: f32,
    list_at: R,
    card_at: R,
    list_max: f32,
    card_max: f32,
    page_max: f32,
    /// Opened by resting on the widget: closes when the pointer leaves both, until the
    /// popup itself is clicked. Holds the widget and when the pointer was last on either.
    hover_from: Option<(HWND, Instant)>,
    hover_close: Duration,
    /// Alerts and rows open the dashboard. When not, they are not clickable at all.
    links: bool,
    /// Which alert is shown when they can't be opened: a click goes to the next.
    finding: usize,
    motion: Motion,
    /// Settings being tried out, for a picture of the popup.
    trial: Option<crate::config::UiConfig>,
    clock: Clock,
    /// Milliseconds between frames while something moves.
    pace: u32,
    /// Only gauges are moving, so a frame needs to draw nothing else.
    gliding: bool,
    gauges: Vec<Gauge>,
    /// How lit each thing under the pointer is, or still is after it left.
    heat: Vec<(Hit, f32)>,
    /// Shown widths of the tile meters and list bars; they follow the real values.
    meters: Vec<f32>,
    bars: HashMap<String, f32>,
    /// The tile outline and the grouping highlight's left edge, sliding to the chosen one.
    tab_at: Option<R>,
    mode_x: f32,
    /// 0..1 while new list or card text comes in.
    list_in: f32,
    card_in: f32,
    /// Scroll positions on screen, on their way to `list_scroll` and `card_scroll`.
    list_shown: f32,
    card_shown: f32,
}

/// A gauge on screen, with what lies under its bar: it can move without drawing the rest again.
struct Gauge {
    track: R,
    clip: Option<R>,
    color: u32,
    of: Of,
    at: (i32, i32, i32, i32),
    under: Vec<u32>,
    /// How long it was last drawn.
    length: f32,
}

enum Of {
    Tile(usize),
    Row(String),
}

/// Where the popup opens.
#[derive(Clone, Copy)]
pub enum Anchor {
    /// Bottom right of the main screen.
    Corner,
    /// Above the tray icon: its centre and its top.
    Tray(f64, f64),
    /// Next to the widget, wherever there is room.
    Beside(RECT, Side),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Auto,
    Above,
    Below,
    Left,
    Right,
}

impl Side {
    pub fn parse(s: &str) -> Side {
        match s {
            "above" => Side::Above,
            "below" => Side::Below,
            "left" => Side::Left,
            "right" => Side::Right,
            _ => Side::Auto,
        }
    }
}

thread_local! {
    static UI: RefCell<Option<Box<Ui>>> = const { RefCell::new(None) };
    static CLOSED: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn with_ui<T>(f: impl FnOnce(&mut Ui) -> T) -> Option<T> {
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut u| u.as_mut().map(|u| f(u))))
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn txt(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().map(|x| txt(x).to_string()).collect()).unwrap_or_default()
}

/// Left edge of a grouping button.
fn mode_left(i: usize) -> f32 {
    PAD + 3.0 + i as f32 * ((INNER - 10.0) / 3.0 + 2.0)
}

/// Places `n` tiles: up to four share one tall row, then the rows get lower as they grow in
/// number, and each row is filled edge to edge. Returns the height too.
fn tile_places(n: usize) -> (Vec<R>, f32) {
    let rows = n.div_ceil(4).max(1);
    let (h, gap) = match rows {
        1 => (84.0, 8.0),
        2 => (54.0, 8.0),
        _ => (39.0, 5.0),
    };
    let mut out = Vec::with_capacity(n);
    for row in 0..rows {
        // the first rows take one more when they don't come out even
        let across = n / rows + usize::from(row < n % rows);
        let w = (INNER - gap * (across.max(1) - 1) as f32) / across.max(1) as f32;
        out.extend((0..across).map(|i| R::new(PAD + i as f32 * (w + gap), TOP + row as f32 * (h + gap), w, h)));
    }
    (out, rows as f32 * (h + gap) - gap)
}

/// How many rows of apps fit when everything else takes `rest`: at most five, at least three.
fn list_height(rest: f32, room: f32) -> f32 {
    let rows = (((room - rest + 2.0) / ROW) as usize).clamp(3, ROWS);
    rows as f32 * ROW - 2.0
}

/// "just now", "4 min ago", "2 h ago".
fn ago(at: u64) -> String {
    match (crate::model::now_ms() / 1000).saturating_sub(at) / 60 {
        0 => "just now".into(),
        m if m < 60 => format!("{m} min ago"),
        m => format!("{} h ago", m / 60),
    }
}

impl Ui {
    fn new(hwnd: HWND, shared: &Arc<Shared>, scale: f32) -> Ui {
        let cfg = shared.cfg();
        Ui {
            hwnd,
            shared: shared.clone(),
            canvas: None,
            scale,
            size: (1, 1),
            theme_name: String::new(),
            theme: theme("night"),
            mode: Mode::parse(&cfg.ui.default_mode),
            tab: None,
            seq: shared.current().seq,
            view: Value::Null,
            stats: Vec::new(),
            values: Vec::new(),
            picked: "",
            list_h: 0.0,
            laid: None,
            hits: Vec::new(),
            hover: None,
            focus: None,
            pointer: None,
            card: Card::Default,
            manual: false,
            asked: String::new(),
            ticket: 0,
            list_scroll: 0.0,
            card_scroll: 0.0,
            page_scroll: 0.0,
            list_at: R::new(0.0, 0.0, 0.0, 0.0),
            card_at: R::new(0.0, 0.0, 0.0, 0.0),
            list_max: 0.0,
            card_max: 0.0,
            page_max: 0.0,
            hover_from: None,
            hover_close: Duration::from_millis(cfg.widget.hover_close_ms),
            links: cfg.ui.click_opens_dashboard,
            finding: 0,
            motion: Motion::Off,
            trial: None,
            clock: Clock::new(),
            pace: 10,
            gliding: false,
            gauges: Vec::new(),
            heat: Vec::new(),
            // Meters and bars rise from nothing as it opens; everything else is there at once.
            meters: Vec::new(),
            bars: HashMap::new(),
            tab_at: None,
            mode_x: 0.0,
            list_in: 1.0,
            card_in: 1.0,
            list_shown: 0.0,
            card_shown: 0.0,
        }
    }

    fn ai_on(&self) -> bool {
        self.view["ai"]["enabled"].as_bool().unwrap_or(false)
    }

    /// Everything but the app list, from top to bottom.
    fn rest_height(&self) -> f32 {
        let below = if self.ai_on() { GAP + CARD + GAP + 38.0 } else { 0.0 };
        self.under_tiles() + 142.0 + below + 43.0
    }

    fn content_height(&self) -> f32 {
        self.rest_height() + self.list_h
    }

    /// Where the alert line starts.
    fn under_tiles(&self) -> f32 {
        TOP + tile_places(self.stats.len()).1 + GAP
    }

    fn refresh(&mut self) {
        let cfg = self.shared.cfg();
        self.view = self.shared.view(self.mode, cfg.top_n);
        let set = self.trial.as_ref().unwrap_or(&cfg.ui);
        self.links = set.click_opens_dashboard;
        self.motion = if self.trial.is_some() { Motion::Off } else { Motion::from(&set.motion) };
        let snap = self.shared.current();
        let top = snap.apps.iter().max_by(|a, b| a.cpu.total_cmp(&b.cpu)).map(|g| g.label.as_str());
        self.stats = set.popup_stats.iter().filter_map(|id| stats::find(id)).collect();
        self.values = self.stats.iter().map(|s| (stats::value(s.id, &snap.system, top, set.decimals), stats::detail(s.id, &snap.system))).collect();
        if set.theme != self.theme_name {
            self.theme_name = set.theme.clone();
            self.theme = theme(&self.theme_name);
            let dark: i32 = self.theme.dark.into();
            set_attribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark);
            set_attribute(self.hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &if self.theme.round < 0.3 { DWMWCP_DONOTROUND } else { DWMWCP_ROUND });
        }
    }

    fn tab(&self) -> &'static str {
        self.tab.unwrap_or_else(|| match txt(&self.view["headline"]["resource"]) {
            "memory" => "memory",
            "disk" => "io",
            "gpu" => "gpu",
            "net" => "net",
            _ => "cpu",
        })
    }

    /// The tile outlined for the list on show, if it has one.
    fn tab_tile(&self) -> Option<usize> {
        let tab = self.tab();
        let own = |s: &&&'static Stat| s.res == tab;
        self.stats.iter().position(|s| own(&s) && s.id == self.picked).or_else(|| self.stats.iter().position(|s| own(&s)))
    }

    /// Lists without a tile get a button beside the list's title: always for the main four,
    /// for Paging and Network only when there is something in them.
    fn busy_enough(&self, res: &str) -> bool {
        num(&self.view["tops"][res][0]["value"]) >= if res == "net" { 10.0 } else { 20.0 }
    }

    /// Makes `r` clickable and says how lit it is, 0..1.
    fn add_hit(&mut self, r: R, hit: Hit) -> f32 {
        let lit = self.heat.iter().find(|h| h.0 == hit).map_or(0.0, |h| h.1);
        self.hits.push((r, hit));
        lit
    }

    /// Moves everything that is on its way somewhere by one frame.
    fn animate(&mut self) {
        self.clock.tick();
        let answers = self.motion >= Motion::Reduced;
        if let Some(h) = &self.hover
            && !self.heat.iter().any(|x| x.0 == *h)
        {
            self.heat.push((h.clone(), 0.0));
        }
        for (hit, lit) in &mut self.heat {
            let to = if self.hover.as_ref() == Some(hit) { 1.0 } else { 0.0 };
            self.clock.ease(lit, to, 0.045, 0.02, answers);
        }
        self.heat.retain(|h| h.1 > 0.0);

        self.tab_at = self.tab_tile().and_then(|i| tile_places(self.stats.len()).0.get(i).copied()).map(|to| {
            let mut at = self.tab_at.unwrap_or(to);
            for (v, to) in [(&mut at.x, to.x), (&mut at.y, to.y), (&mut at.w, to.w), (&mut at.h, to.h)] {
                self.clock.ease(v, to, 0.05, 0.4, answers);
            }
            at
        });
        self.clock.ease(&mut self.mode_x, mode_left(self.mode as usize), 0.05, 0.4, answers);
        self.clock.ease(&mut self.list_in, 1.0, 0.06, 0.02, answers);
        self.clock.ease(&mut self.card_in, 1.0, 0.09, 0.02, answers);
        self.clock.ease(&mut self.list_shown, self.list_scroll, 0.05, 0.5, answers);
        self.clock.ease(&mut self.card_shown, self.card_scroll, 0.05, 0.5, answers);
        let others = self.clock.moving;
        self.pace = if others { 10 } else { 20 };
        self.ease_gauges();
        self.gliding = self.clock.moving && !others;
    }

    fn ease_gauges(&mut self) {
        // Numbers that change several times a second are motion enough.
        let glides = self.motion == Motion::Full && num(&self.view["me"]["sample_ms"]) >= 500.0;
        self.meters.resize(self.values.len(), 0.0);
        for (shown, (value, _)) in self.meters.iter_mut().zip(&self.values) {
            self.clock.ease(shown, value.level.unwrap_or(0.0).clamp(0.0, 100.0), 0.07, 1.0, glides);
        }
        let mut bars = HashMap::new();
        for it in self.view["tops"][self.tab()].as_array().into_iter().flatten() {
            let key = txt(&it["key"]);
            let mut shown = self.bars.get(key).copied().unwrap_or(0.0);
            self.clock.ease(&mut shown, num(&it["share"]).clamp(0.02, 1.0) as f32, 0.07, 0.006, glides);
            bars.insert(key.to_string(), shown);
        }
        self.bars = bars;
    }

    /// How long a gauge is right now.
    fn bar_length(&self, track: R, of: &Of) -> f32 {
        let share = match of {
            Of::Tile(i) => self.meters.get(*i).copied().unwrap_or(0.0).clamp(2.0, 100.0) / 100.0,
            Of::Row(key) => self.bars.get(key).copied().unwrap_or(0.0).max(0.01),
        };
        track.w * share
    }

    fn draw_bar(&self, c: &Canvas, track: R, color: u32, length: f32) {
        c.fill(R::new(track.x, track.y, length, track.h), track.h / 2.0, color);
    }

    /// Draws a gauge and remembers it for `glide`. Nothing may be drawn over it afterwards.
    fn gauge(&mut self, c: &Canvas, track: R, clip: Option<R>, color: u32, of: Of) {
        c.fill(track, track.h / 2.0, self.theme.track);
        let at = c.pixels(track, self.scale, self.page_scroll);
        let under = c.lift(at);
        let length = self.bar_length(track, &of);
        self.draw_bar(c, track, color, length);
        self.gauges.push(Gauge { track, clip, color, of, at, under, length });
    }

    /// One frame in which only the gauges move: a small part of the cost of a whole one, and
    /// it happens after every reading.
    fn glide(&mut self) {
        let Some(c) = self.canvas.take() else { return };
        self.clock.tick();
        self.ease_gauges();
        unsafe {
            GdipResetWorldTransform(c.g);
            GdipScaleWorldTransform(c.g, self.scale, self.scale, MatrixOrderPrepend);
            GdipTranslateWorldTransform(c.g, 0.0, -self.page_scroll, MatrixOrderPrepend);
        }
        // Most gauges hardly move from one reading to the next: leave those alone.
        let mut gauges = std::mem::take(&mut self.gauges);
        let mut moved = Vec::new();
        for g in &mut gauges {
            let length = self.bar_length(g.track, &g.of);
            if (length - g.length).abs() * self.scale < 0.1 {
                continue;
            }
            g.length = length;
            c.put_back(g.at, &g.under);
            c.clip(g.clip);
            self.draw_bar(&c, g.track, g.color, length);
            moved.push(g.at);
        }
        self.gauges = gauges;
        c.clip(None);
        unsafe {
            if !moved.is_empty() {
                GdipFlush(c.g, FlushIntentionSync);
                let hdc = GetDC(self.hwnd);
                for (x, y, w, h) in moved {
                    BitBlt(hdc, x, y, w, h, c.dc, x, y, SRCCOPY);
                }
                ReleaseDC(self.hwnd, hdc);
            }
            if !self.clock.moving {
                self.gliding = false;
                KillTimer(self.hwnd, T_FRAME);
            }
        }
        self.canvas = Some(c);
    }

    /// A different list: its rows slide in and its bars grow.
    fn new_list(&mut self) {
        (self.list_scroll, self.list_shown, self.list_in) = (0.0, 0.0, 0.0);
        self.bars.clear();
    }

    // ------------------------------------------------------------ one frame

    fn draw(&mut self, c: &mut Canvas) {
        self.animate();
        let t = self.theme;
        let height = self.size.1 as f32 / self.scale;
        self.page_max = (self.content_height() - height).max(0.0);
        self.page_scroll = self.page_scroll.min(self.page_max);
        self.hits.clear();
        self.gauges.clear();
        unsafe {
            GdipResetWorldTransform(c.g);
            c.clip(None);
        }
        c.dress(&t);
        c.background(t, self.scale, |c| {
            // a wash of the theme over the acrylic, with two soft lights and a sheen
            c.fill(R::new(0.0, 0.0, W, height), 0.0, alpha(t.bg, t.wash));
            c.glow(50.0, 30.0, 190.0, t.glow_a);
            c.glow(370.0, height - 20.0, 210.0, t.glow_b);
            c.glow(100.0, -74.0, 260.0, t.sheen);
            // Content keeps clear of the rim, except for a line that scrolls over it.
            c.stroke_exactly(R::new(0.5, 0.5, W - 1.0, height - 1.0), if t.round < 0.3 { 0.0 } else { 8.0 }, t.rim, 1.0);
            c.fill(R::new(8.0, 0.5, W - 16.0, 1.0), 0.0, t.rim_top);
        });
        unsafe { GdipTranslateWorldTransform(c.g, 0.0, -self.page_scroll, MatrixOrderPrepend) };

        self.draw_header(c);
        self.draw_tiles(c);
        let mut y = self.under_tiles();
        self.draw_finding(c, R::new(PAD, y, INNER, 52.0));
        self.draw_modes(c, y + 64.0);
        self.draw_list(c, y + 114.0);
        y += 142.0 + self.list_h + GAP;
        if self.ai_on() {
            self.draw_card(c, R::new(PAD, y, INNER, CARD));
            y += CARD + GAP;
            let r = R::new(PAD, y, INNER, 38.0);
            let hot = self.add_hit(r, Hit::Ask);
            self.keep(c, SLOT_ASK, hot.to_bits(), r, |c| {
                c.fill(r, 12.0, t.insight);
                c.fill(r, 12.0, fade(t.insight, hot));
                c.stroke(r, 12.0, alpha(t.accent, 0.45 + 0.35 * hot), 1.0);
                let label = "Ask AI what matters";
                let (w, _) = c.measure(label, Face::Semi, 13.0, INNER, false);
                let x = PAD + (INNER - w - 22.0) / 2.0;
                c.star(x + 7.0, y + 19.0, 7.0 + hot, t.text);
                c.line_text(label, Face::Semi, 13.0, t.text, x + 22.0, y + 10.0, w + 8.0);
            });
            y += 50.0;
        }
        // footer
        let me = &self.view["me"];
        c.dot(PAD + 5.0, y + 8.0, 3.0, t.calm);
        let foot = format!("Sentio {:.1}% · {} · {} processes", num(&me["cpu"]), bytes(num(&me["private"])), num(&self.view["processes"]));
        c.line_text(&foot, Face::Mono, 11.0, t.dim, PAD + 14.0, y + 1.0, 270.0);
        c.text(txt(&self.view["ui"]["hotkey"]), Face::Mono, 11.0, t.dim, R::new(PAD + 200.0, y + 1.0, INNER - 202.0, 17.0), false, RIGHT);

        // keyboard focus, above everything
        if let Some((r, _)) = self.focus.and_then(|i| self.hits.get(i)) {
            c.stroke(R::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), 11.0, t.accent, 2.0);
        }
        unsafe { GdipTranslateWorldTransform(c.g, 0.0, self.page_scroll, MatrixOrderPrepend) };
        c.clip(None);
    }

    /// Draws something that hardly ever changes: see `Canvas::keep`.
    fn keep(&self, c: &mut Canvas, slot: usize, look: impl std::hash::Hash, r: R, draw: impl FnOnce(&mut Canvas)) {
        let at = c.pixels(r, self.scale, self.page_scroll);
        c.keep(slot, look, &self.theme, at, draw);
    }

    fn draw_header(&mut self, c: &mut Canvas) {
        let t = self.theme;
        let h = self.view["headline"].clone();
        let state = txt(&h["state"]);
        self.keep(c, SLOT_MARK, t.state(state), R::new(PAD, 20.0, 46.0, 46.0), |c| c.mark(PAD, 20.0, 46.0, t.state(state)));
        let text = match txt(&h["text"]) {
            "" => "Sensing…",
            s => s,
        };
        let (x, w) = (74.0, if self.links { 222.0 } else { 268.0 });
        let (_, th) = c.measure(text, Face::Semi, 15.0, w, true);
        let th = th.min(40.0);
        let top = PAD + (54.0 - 13.0 - th) / 2.0;
        c.line_text(&state.to_uppercase(), Face::MonoBold, 11.0, t.state(state), x, top, w);
        c.text(text, Face::Semi, 15.0, t.text, R::new(x, top + 13.0, w, 41.0), true, LEFT);

        for (bx, hit) in [(304.0, Hit::Dashboard), (350.0, Hit::Settings)] {
            if hit == Hit::Dashboard && !self.links {
                continue;
            }
            let r = R::new(bx, 26.0, 34.0, 34.0);
            let gear = hit == Hit::Settings;
            let hot = self.add_hit(r, hit);
            if hot > 0.0 {
                c.fill(r, 10.0, fade(t.tile_hover, hot));
                c.stroke(r, 10.0, fade(t.rim, hot), 1.0);
            }
            let color = mix(t.dim, t.text, hot);
            if gear {
                c.text("\u{E713}", Face::Icons, 16.0, color, R::new(r.x, r.y + 9.0, r.w, 20.0), false, CENTER);
            } else {
                let k = 17.0 / 24.0;
                for (rx, ry, rw, rh) in [(3.0, 3.0, 7.0, 9.0), (14.0, 3.0, 7.0, 5.0), (14.0, 12.0, 7.0, 9.0), (3.0, 16.0, 7.0, 5.0)] {
                    c.stroke(R::new(r.x + 8.5 + rx * k, r.y + 8.5 + ry * k, rw * k, rh * k), 1.1, color, 1.3);
                }
            }
        }
    }

    fn draw_tiles(&mut self, c: &mut Canvas) {
        let t = self.theme;
        let on = self.tab_tile();
        for (i, r) in tile_places(self.stats.len()).0.into_iter().enumerate() {
            let (stat, (value, detail)) = (self.stats[i], self.values[i].clone());
            // A stat with no list of apps behind it is only to be read.
            let hot = if stat.res.is_empty() { 0.0 } else { self.add_hit(r, Hit::Tile(stat.id)) };
            // (icon, label, label's top, number, number's top, meter's top and height)
            let (tall, icon, small, ly, large, vy, my, mh) = match r.h as i32 {
                60.. => (true, 13.0, 11.0, 7.0, 19.0, 23.0, 51.0, 4.0),
                45..60 => (false, 12.0, 10.5, 6.0, 15.5, 21.0, 45.0, 3.0),
                _ => (false, 11.0, 9.5, 4.0, 13.0, 16.0, 34.0, 2.0),
            };
            let (x, w) = (r.x + 9.0, r.w - 17.0);
            let fill = mix(t.tile, t.tile_hover, if on == Some(i) { 1.0 } else { hot });
            self.keep(c, SLOT_TILES + i, (stat.id, fill), r, |c| {
                c.panel(r, if tall { 14.0 } else { 11.0 }, fill, &t);
                c.icon(stat.icon, x, r.y + ly + small * 0.7 - icon / 2.0, icon, t.dim);
                c.line_text(stat.label, Face::Sans, small, t.dim, x + icon + 4.0, r.y + ly, w - icon - 3.0);
            });

            let uw = if value.unit.is_empty() { 0.0 } else { c.width(value.unit, Face::Sans, large * 0.62) + 3.0 };
            let (nw, _) = c.measure(&value.number, Face::Display, large, 1000.0, false);
            // names and long times shrink a little before they are cut short
            let k = ((w - uw) / nw.max(1.0)).clamp(0.7, 1.0);
            let nw = (nw * k + 1.0).min(w - uw + 1.0);
            c.line_text(&value.number, Face::Display, large * k, t.text, x, r.y + vy + large * (1.0 - k) * 0.8, nw);
            c.line_text(value.unit, Face::Sans, large * 0.62, t.dim, x + nw + 2.0, r.y + vy + large * 0.42, uw + 3.0);

            if value.level.is_some() {
                let track = R::new(x, r.y + my, w, mh);
                self.gauge(c, track, None, t.load(value.load), Of::Tile(i));
            }
            if tall {
                for (line, y) in detail.iter().filter(|d| !d.is_empty()).zip([57.0, 68.5]) {
                    let (dw, _) = c.measure(line, Face::Sans, 10.0, 1000.0, false);
                    c.line_text(line, Face::Sans, 10.0 * (w / dw.max(1.0)).clamp(0.8, 1.0), t.dim, x, r.y + y, w + 2.0);
                }
            }
        }
        if let Some(r) = self.tab_at {
            c.stroke(r, if r.h > 60.0 { 14.0 } else { 11.0 }, t.accent, 1.0);
        }
    }

    /// One line for the worst finding. The rest are counted; a click lists them on the
    /// dashboard or, when clicks don't open it, shows the next one here.
    fn draw_finding(&mut self, c: &mut Canvas, r: R) {
        let t = self.theme;
        let findings = self.view["findings"].as_array().cloned().unwrap_or_default();
        let hot = if self.links || findings.len() > 1 { self.add_hit(r, Hit::Finding) } else { 0.0 };
        c.panel(r, 12.0, mix(t.tile, t.tile_hover, hot), &t);
        let shown = if self.links { 0 } else { self.finding % findings.len().max(1) };
        let Some(f) = findings.get(shown) else {
            // a high figure shows in the header at once, an alert only when it lasts
            let calm = matches!(txt(&self.view["headline"]["state"]), "calm" | "");
            c.dot(r.x + 14.0, r.y + 26.0, 4.0, if calm { t.calm } else { t.dim });
            c.line_text(if calm { "Nothing needs attention" } else { "No alerts so far: nothing has stayed high for long" }, Face::Sans, 12.5, t.dim, r.x + 27.0, r.y + 17.0, 300.0);
            return;
        };
        c.dot(r.x + 14.0, r.y + 26.0, 4.0, t.level(txt(&f["level"])));
        let mut w = r.w - 37.0;
        if findings.len() > 1 {
            let chip = if self.links { format!("+{} more", findings.len() - 1) } else { format!("{} of {}", shown + 1, findings.len()) };
            let (cw, _) = c.measure(&chip, Face::Mono, 10.0, 100.0, false);
            let pill = R::new(r.x + r.w - cw - 22.0, r.y + 18.0, cw + 12.0, 16.0);
            c.fill(pill, 8.0, t.track);
            c.line_text(&chip, Face::Mono, 10.0, t.dim, pill.x + 6.0, pill.y + 1.5, cw + 6.0);
            w -= cw + 21.0;
        }
        let culprits = strings(&f["culprits"]);
        let more = if culprits.is_empty() { txt(&f["detail"]).to_string() } else { culprits[..culprits.len().min(2)].join(" · ") };
        // The headline may already be the title; don't print it twice.
        if f["title"] == self.view["headline"]["text"] {
            c.line_text(&more, Face::Sans, 12.5, t.text, r.x + 27.0, r.y + 17.0, w);
        } else {
            c.line_text(txt(&f["title"]), Face::Sans, 12.5, t.text, r.x + 27.0, r.y + 8.0, w);
            c.line_text(&more, Face::Sans, 11.5, t.dim, r.x + 27.0, r.y + 27.0, w);
        }
    }

    fn draw_modes(&mut self, c: &mut Canvas, y: f32) {
        let t = self.theme;
        c.panel(R::new(PAD, y, INNER, 36.0), 12.0, t.tile, &t);
        let w = (INNER - 10.0) / 3.0;
        let at = R::new(self.mode_x, y + 3.0, w, 30.0);
        c.fill(at, 9.0, t.tile_hover);
        c.fill(R::new(at.x + 8.0, at.y, at.w - 16.0, 1.0), 0.0, t.rim_top);
        for (i, (mode, label)) in [(Mode::App, "Apps"), (Mode::Project, "Projects"), (Mode::Process, "Processes")].into_iter().enumerate() {
            let r = R::new(mode_left(i), y + 3.0, w, 30.0);
            let on = self.mode == mode;
            let hot = self.add_hit(r, Hit::Mode(mode));
            let color = mix(t.dim, t.text, if on { 1.0 } else { hot });
            c.text(label, Face::Semi, 12.0, color, R::new(r.x, r.y + 6.5, r.w, 20.0), false, CENTER);
        }
    }

    fn draw_list(&mut self, c: &mut Canvas, y: f32) {
        let t = self.theme;
        let tab = self.tab();
        let title = match tab {
            "memory" => "RAM",
            "io" => "disk",
            "gpu" => "GPU",
            "faults" => "paging",
            "net" => "network",
            "handles" => "handles",
            _ => "CPU",
        };
        let mut right = PAD + INNER;
        for (res, label) in [("net", "Network"), ("faults", "Paging"), ("gpu", "GPU"), ("io", "Disk"), ("memory", "RAM"), ("cpu", "CPU")] {
            let tile = self.stats.iter().any(|s| s.res == res);
            let main = !matches!(res, "net" | "faults");
            if tile || (tab != res && !main && !self.busy_enough(res)) {
                continue;
            }
            let (w, _) = c.measure(label, Face::Sans, 11.0, 90.0, false);
            let r = R::new(right - w - 14.0, y, w + 14.0, 21.0);
            right = r.x - 2.0;
            let hot = self.add_hit(r, Hit::More(res));
            if tab == res {
                c.fill(r, 8.0, t.tile_hover);
            }
            c.line_text(label, Face::Sans, 11.0, mix(t.dim, t.text, if tab == res { 1.0 } else { hot }), r.x + 7.0, r.y + 3.0, w + 6.0);
        }
        let room = right - PAD - 6.0;
        let long = format!("Using the most {title}");
        let title = if c.measure(&long, Face::Semi, 12.5, 400.0, false).0 < room { long } else { format!("Top {title}") };
        c.line_text(&title, Face::Semi, 12.5, t.text, PAD + 2.0, y + 1.0, room);

        let view = R::new(PAD, y + 28.0, INNER, self.list_h);
        let items = self.view["tops"][tab].as_array().cloned().unwrap_or_default();
        self.list_at = view;
        self.list_max = (items.len() as f32 * 37.0 - 2.0 - view.h).max(0.0);
        self.list_scroll = self.list_scroll.min(self.list_max);
        self.list_shown = self.list_shown.min(self.list_max);
        // rows arriving after a change of list: a short slide while they appear
        let (k, slide) = (self.list_in, (1.0 - self.list_in) * 10.0);
        if items.is_empty() {
            c.line_text("Nothing measurable right now.", Face::Sans, 12.0, t.dim, view.x + 8.0, view.y + 5.0, 300.0);
            return;
        }
        let width = if self.list_max > 0.0 { view.w - 8.0 } else { view.w };
        // room for the chevron when rows can be opened
        let end = if self.links { 24.0 } else { 12.0 };
        c.clip(Some(view));
        for (i, it) in items.iter().enumerate() {
            let y = view.y + i as f32 * 37.0 - self.list_shown;
            if y + 35.0 <= view.y || y >= view.y + view.h {
                continue;
            }
            let mut r = R::new(view.x, y, width, 35.0);
            // only the part inside the list can be clicked
            let top = r.y.max(view.y);
            let key = txt(&it["key"]);
            if self.links {
                let hot = self.add_hit(R::new(r.x, top, r.w, (r.y + r.h).min(view.y + view.h) - top), Hit::Row(key.to_string()));
                if hot > 0.0 {
                    c.fill(r, 10.0, fade(t.tile_hover, hot));
                    c.text("›", Face::Sans, 14.0, fade(t.dim, hot), R::new(r.x + r.w - 18.0 + 2.0 * hot, y + 3.0, 10.0, 20.0), false, LEFT);
                }
            }
            r.x += slide;
            let value = txt(&it["display"]);
            let (vw, _) = c.measure(value, Face::MonoBold, 13.0, 160.0, false);
            c.text(value, Face::MonoBold, 13.0, fade(t.text, k), R::new(r.x + r.w - end - vw, y + 6.0, vw + 4.0, 20.0), false, LEFT);
            let count = num(&it["count"]) as u64;
            let chip = (count > 1).then(|| count.to_string());
            let cw = chip.as_ref().map(|s| c.measure(s, Face::Mono, 10.0, 60.0, false).0 + 12.0);
            let room = r.w - end - vw - 16.0 - cw.map_or(0.0, |w| w + 6.0);
            let label = txt(&it["label"]);
            let (lw, _) = c.measure(label, Face::Sans, 13.0, 600.0, false);
            c.line_text(label, Face::Sans, 13.0, fade(t.text, k), r.x + 8.0, y + 5.0, room.min(lw + 6.0));
            if let (Some(s), Some(cw)) = (chip, cw) {
                let pill = R::new(r.x + 8.0 + room.min(lw) + 6.0, y + 6.0, cw, 16.0);
                c.fill(pill, 8.0, fade(t.track, k));
                c.line_text(&s, Face::Mono, 10.0, fade(t.dim, k), pill.x + 6.0, pill.y + 1.5, cw);
            }
            let bar = R::new(r.x + 8.0, y + 27.0, r.w - 16.0, 3.0);
            self.gauge(c, bar, Some(view), t.accent, Of::Row(key.to_string()));
        }
        c.clip(None);
        scrollbar(c, view, self.list_shown, self.list_max, &t);
    }

    /// What the AI said, in a card of one size: who and when stay put, the text scrolls. While
    /// there is more, the last lines fade out behind a button that says so.
    fn draw_card(&mut self, c: &mut Canvas, r: R) {
        let t = self.theme;
        let ai = &self.view["ai"];
        let credentials = ai["credentials"].as_bool().unwrap_or(false);
        let hover = ai["hover_insights"].as_bool().unwrap_or(false);
        // (text, kind): h headline, p finding, a action, b plain
        let mut parts: Vec<(String, u8)> = Vec::new();
        let (mut link, mut when, mut color) = (false, String::new(), t.accent);
        let who = match &self.card {
            Card::Looking(focus) => {
                // the dots count up, on the refresh timer
                let dots = if self.motion == Motion::Off { 3 } else { 1 + (crate::model::now_ms() / 400 % 3) as usize };
                parts.push((format!("Reading {focus}{}", ".".repeat(dots)), b'h'));
                "AI is looking"
            }
            Card::Error(e) => {
                parts.push((e.clone(), b'b'));
                color = t.strained;
                "AI could not answer"
            }
            Card::Insight { auto, at, severity, headline, points, actions } => {
                parts.push((headline.clone(), b'h'));
                parts.extend(points.iter().map(|p| (p.clone(), b'p')));
                parts.extend(actions.iter().map(|a| (a.clone(), b'a')));
                when = ago(*at);
                color = match severity.as_str() {
                    "act" => t.critical,
                    "watch" => t.strained,
                    _ => t.accent,
                };
                if *auto { "AI noticed" } else { "AI says" }
            }
            Card::NoCredentials | Card::Default if !credentials => {
                parts.push(("Get a plain-words read on what is slowing this machine".into(), b'h'));
                parts.push(("Paste an API key in Settings".into(), b'a'));
                if matches!(self.card, Card::NoCredentials) {
                    parts.push((crate::provider::get(&self.shared.ai.cfg().provider).no_credentials(), b'b'));
                }
                link = true;
                "AI"
            }
            Card::NoCredentials | Card::Default => {
                parts.push(("Nothing to report yet".into(), b'h'));
                parts.push((if hover { "Rest the pointer on a tile for a quick read, or ask below." } else { "Ask below for a read on this machine." }.into(), b'b'));
                "AI"
            }
        };
        if link {
            self.add_hit(r, Hit::Settings);
        }
        self.keep(c, SLOT_CARD, (who, color), r, |c| {
            c.fill(r, 14.0, t.insight);
            // a light in the corner, in the colour of how serious it is
            c.glow_in(r, 14.0, r.x + 14.0, r.y + 6.0, 120.0, alpha(color, 0.2));
            c.stroke(r, 14.0, alpha(color, 0.45), 1.0);
            c.star(r.x + 20.0, r.y + 19.0, 6.5, color);
            c.line_text(who, Face::Semi, 12.0, mix(color, t.text, 0.25), r.x + 32.0, r.y + 10.0, 180.0);
        });
        c.text(&when, Face::Sans, 11.0, t.dim, R::new(r.x + r.w - 134.0, r.y + 11.0, 120.0, 17.0), false, RIGHT);

        let view = R::new(r.x + 14.0, r.y + 33.0, r.w - 28.0, r.h - 41.0);
        if self.laid.as_ref().is_none_or(|l| l.0 != parts || l.1 != self.theme_name) {
            let (runs, height) = lay_out(c, &parts, view.w - 8.0);
            self.laid = Some((parts, self.theme_name.clone(), runs, height));
        }
        let Some((_, _, runs, height)) = &self.laid else { return };
        self.card_at = r;
        // A line or two of air at the end, so the last words clear the button's place.
        self.card_max = if *height <= view.h { 0.0 } else { height + 4.0 - view.h };
        self.card_scroll = self.card_scroll.min(self.card_max);
        self.card_shown = self.card_shown.min(self.card_max);
        let (at, k) = (self.card_shown, self.card_in);
        // 1 while there is plenty left below (or above), falling to 0 at the end
        let below = ((self.card_max - at) / 16.0).clamp(0.0, 1.0);
        let above = (at / 16.0).clamp(0.0, 1.0);
        c.clip(Some(view));
        for run in runs {
            let y = view.y + run.y - at + (1.0 - k) * 6.0;
            if y + run.px * 1.6 < view.y || y > view.y + view.h {
                continue;
            }
            let end = ((view.y + view.h - 14.0 - y - run.px) / 26.0).clamp(0.0, 1.0);
            let start = ((y - view.y + 6.0) / 12.0).clamp(0.0, 1.0);
            let shown = k * (1.0 - below * (1.0 - end)) * (1.0 - above * (1.0 - start));
            let ink = match run.ink {
                Ink::Strong => t.text,
                Ink::Body => mix(t.dim, t.text, 0.55),
                Ink::Accent => mix(color, t.text, 0.2),
            };
            if run.text.is_empty() {
                c.dot(view.x + run.x, y + run.px * 0.72, 2.2, fade(color, shown));
            } else {
                c.line_text(&run.text, run.face, run.px, fade(ink, shown), view.x + run.x, y, view.w + 20.0);
            }
        }
        c.clip(None);
        scrollbar(c, R::new(view.x, view.y, view.w + 7.0, view.h), at, self.card_max, &t);
        if below > 0.0 {
            let b = R::new(r.x + r.w / 2.0 - 40.0, r.y + r.h - 26.0, 80.0, 20.0);
            let hot = if below >= 1.0 { self.add_hit(b, Hit::ReadOn) } else { 0.0 };
            // opaque, or the text behind would show through
            c.fill(b, 10.0, fade(mix(t.bg | 0xFF00_0000, color, 0.24 + 0.16 * hot), below));
            c.stroke(b, 10.0, alpha(color, 0.7 * below), 1.0);
            c.line_text("More", Face::Semi, 11.0, fade(t.text, below), b.x + 18.0, b.y + 2.0, 40.0);
            let down = b.y + 9.5 + hot;
            c.icon("M 3 5 L 8 10.5 L 13 5", b.x + 50.0, down - 5.5, 11.0, fade(t.text, below));
        }
    }

    // ------------------------------------------------------------ acting

    fn invalidate(&self) {
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    fn ask(&mut self, focus: &str, source: &'static str) {
        self.manual = true;
        self.asked = focus.to_string();
        (self.card_scroll, self.card_shown, self.card_in) = (0.0, 0.0, 0.0);
        self.ticket += 1;
        if !self.view["ai"]["credentials"].as_bool().unwrap_or(false) {
            self.card = Card::NoCredentials;
            return;
        }
        self.card = Card::Looking(if focus == "overall" { "the machine".into() } else { focus.to_string() });
        let (shared, focus, mode, ticket, hwnd) = (self.shared.clone(), focus.to_string(), self.mode, self.ticket, self.hwnd as usize);
        std::thread::spawn(move || {
            let answer = shared
                .ai
                .insight(&shared, &focus, None, mode, source, false)
                .map(|v| serde_json::to_value(v).unwrap_or(Value::Null));
            *ANSWER.lock().unwrap() = Some((ticket, answer));
            unsafe { PostMessageW(hwnd as HWND, WM_ANSWER, 0, 0) };
        });
    }

    fn show_insight(&mut self, j: &Value) {
        let i = &j["insight"];
        // the same answer again only gets older
        if !matches!(&self.card, Card::Insight { headline, .. } if headline == txt(&i["headline"])) {
            self.card_in = 0.0;
        }
        self.card = Card::Insight {
            auto: j["source"] == "auto",
            at: j["at"].as_u64().unwrap_or(crate::model::now_ms() / 1000),
            severity: txt(&i["severity"]).to_string(),
            headline: txt(&i["headline"]).to_string(),
            points: strings(&i["points"]),
            actions: strings(&i["actions"]),
        };
    }

    /// Shows the latest automatic insight unless the user asked for something else.
    fn follow_auto(&mut self) {
        if self.manual {
            return;
        }
        let latest = self.view["ai"]["latest"].clone();
        if latest["source"] == "auto" {
            self.show_insight(&latest);
        }
    }

    /// Returns true when the popup should close.
    fn activate(&mut self, hit: Hit) -> bool {
        let port = self.shared.port;
        match hit {
            Hit::Finding if !self.links => {
                self.finding += 1;
                return false;
            }
            Hit::Dashboard | Hit::Finding => open(&format!("http://127.0.0.1:{port}/")),
            Hit::Settings => open(&format!("http://127.0.0.1:{port}/settings")),
            Hit::Row(key) => open(&format!("http://127.0.0.1:{port}/?group={}&mode={}", encode(&key), self.mode.key())),
            Hit::Mode(mode) => {
                if self.mode != mode {
                    self.mode = mode;
                    self.new_list();
                    self.refresh();
                }
                return false;
            }
            Hit::Tile(id) => {
                let res = stats::find(id).map_or("cpu", |s| s.res);
                if self.tab() != res {
                    self.new_list();
                }
                (self.tab, self.picked) = (Some(res), id);
                return false;
            }
            Hit::ReadOn => {
                self.card_scroll = (self.card_scroll + CARD - 74.0).min(self.card_max);
                return false;
            }
            Hit::More(res) => {
                if self.tab() != res {
                    self.new_list();
                }
                self.tab = Some(res);
                return false;
            }
            Hit::Ask => {
                self.ask("overall", "manual");
                return false;
            }
        }
        true
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        let (x, y) = (x as f32 / self.scale, y as f32 / self.scale + self.page_scroll);
        self.hits.iter().rev().find(|(r, _)| r.has(x, y)).map(|(_, h)| h.clone())
    }

    fn pointer_moved(&mut self, x: i32, y: i32) {
        let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
        unsafe { TrackMouseEvent(&mut track) };
        // A popup opening under a still pointer is not a move.
        let moved = self.pointer.is_some_and(|p| p != (x, y));
        self.pointer = Some((x, y));
        let hit = self.hit_at(x, y);
        if hit != self.hover {
            unsafe { KillTimer(self.hwnd, T_HOVER) };
            self.hover = hit.clone();
            self.invalidate();
        }
        let ai = &self.view["ai"];
        let wanted = |k: &str| ai[k].as_bool().unwrap_or(false);
        if let Some(Hit::Tile(id)) = hit
            && let Some(res) = stats::find(id).map(|s| s.res)
            && moved
            && wanted("enabled")
            && wanted("hover_insights")
            && wanted("credentials")
            && self.asked != res
        {
            let delay = ai["hover_delay_ms"].as_u64().unwrap_or(700) as u32;
            unsafe { SetTimer(self.hwnd, T_HOVER, delay, None) };
        }
    }

    fn wheel(&mut self, delta: i32, x: i32, y: i32) {
        let (x, y) = (x as f32 / self.scale, y as f32 / self.scale + self.page_scroll);
        let by = -(delta as f32) / 120.0 * 48.0;
        if self.list_at.has(x, y) && self.list_max > 0.0 {
            self.list_scroll = (self.list_scroll + by).clamp(0.0, self.list_max);
        } else if self.card_at.has(x, y) && self.card_max > 0.0 {
            self.card_scroll = (self.card_scroll + by).clamp(0.0, self.card_max);
        } else {
            self.page_scroll = (self.page_scroll + by).clamp(0.0, self.page_max);
        }
        self.invalidate();
    }

    fn paint(&mut self) {
        let mut ps: PAINTSTRUCT = unsafe { zeroed() };
        let hdc = unsafe { BeginPaint(self.hwnd, &mut ps) };
        if self.canvas.as_ref().is_none_or(|c| c.size != self.size) {
            self.canvas = Canvas::new(self.size.0, self.size.1);
        }
        if let Some(mut c) = self.canvas.take() {
            self.draw(&mut c);
            unsafe {
                GdipFlush(c.g, FlushIntentionSync);
                BitBlt(hdc, 0, 0, self.size.0, self.size.1, c.dc, 0, 0, SRCCOPY);
            }
            self.canvas = Some(c);
        }
        unsafe {
            EndPaint(self.hwnd, &ps);
            if self.clock.moving {
                SetTimer(self.hwnd, T_FRAME, self.pace, None);
            } else {
                KillTimer(self.hwnd, T_FRAME);
            }
        }
    }
}

fn scrollbar(c: &Canvas, view: R, at: f32, max: f32, t: &Theme) {
    if max <= 0.0 {
        return;
    }
    let h = (view.h * view.h / (view.h + max)).max(20.0);
    let x = view.x + view.w - 3.0;
    c.fill(R::new(x, view.y, 3.0, view.h), 1.5, t.track);
    c.fill(R::new(x, view.y + (view.h - h) * at / max, 3.0, h), 1.5, mix(t.dim, t.accent, 0.4));
}

/// Places the AI's text in a column `w` wide. Figures and their units are set strong, so the
/// numbers can be picked out without reading every word. Returns the runs and the height.
fn lay_out(c: &mut Canvas, parts: &[(String, u8)], w: f32) -> (Vec<Run>, f32) {
    let (mut runs, mut y) = (Vec::new(), 0.0);
    for (i, (text, kind)) in parts.iter().enumerate() {
        // (face, its strong face, size, line height, indent, space above)
        let (face, strong, px, line, indent, above) = match kind {
            b'h' => (Face::Display, Face::Display, 15.5, 20.5, 0.0, 0.0),
            b'p' => (Face::Sans, Face::Semi, 12.5, 18.0, 13.0, 7.0),
            b'a' => (Face::Semi, Face::Semi, 12.5, 18.0, 17.0, 8.0),
            _ => (Face::Sans, Face::Semi, 12.5, 18.0, 0.0, 5.0),
        };
        y += if i > 0 { above } else { 0.0 };
        match kind {
            b'p' => runs.push(Run { text: String::new(), x: 3.0, y, face, px, ink: Ink::Accent }),
            b'a' => runs.push(Run { text: "→".into(), x: 0.0, y, face: Face::Semi, px, ink: Ink::Accent }),
            _ => {}
        }
        let space = c.measure("a a", face, px, 200.0, false).0 - 2.0 * c.measure("a", face, px, 200.0, false).0;
        let mut x = indent;
        let mut number = false;
        for word in text.split_whitespace() {
            let unit = number && ["%", "B", "KB", "MB", "GB", "TB", "KB/s", "MB/s", "GB/s", "ms", "s", "°C", "min", "GHz", "W"].contains(&word.trim_end_matches([',', '.', ';', ')', ':']));
            number = word.chars().any(|ch| ch.is_ascii_digit());
            let bold = number || unit;
            let (f, ink) = match kind {
                b'h' => (face, Ink::Strong),
                b'a' => (face, Ink::Strong),
                _ if bold => (strong, Ink::Strong),
                _ => (face, Ink::Body),
            };
            let (ww, _) = c.measure(word, f, px, 2000.0, false);
            if x > indent && x + ww > w {
                x = indent;
                y += line;
            }
            // words set alike follow in one run
            match runs.last_mut() {
                Some(r) if x > indent && r.face == f && r.ink == ink && r.y == y && r.x >= indent => {
                    r.text.push(' ');
                    r.text.push_str(word);
                    x = r.x + c.measure(&r.text, f, px, 2000.0, false).0 + space;
                }
                _ => {
                    runs.push(Run { text: word.into(), x, y, face: f, px, ink });
                    x += ww + space;
                }
            }
        }
        y += line;
    }
    (runs, y)
}

/// Percent-encodes a group key for the dashboard's address.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn open(url: &str) {
    crate::open_browser(url);
}

// ================================================================== window

fn set_attribute<T>(hwnd: HWND, attribute: i32, value: &T) {
    unsafe { DwmSetWindowAttribute(hwnd, attribute as u32, value as *const T as *const c_void, size_of::<T>() as u32) };
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let at = || ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
    let later_close = || unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
    match msg {
        WM_PAINT if with_ui(Ui::paint).is_some() => 0,
        WM_ERASEBKGND => 1,
        // Windows draws its glass only behind an active window; this one always counts as such.
        WM_NCACTIVATE => unsafe { DefWindowProcW(hwnd, msg, 1, lparam) },
        WM_ACTIVATE => {
            // Leaving the popup closes it.
            if (wparam & 0xFFFF) as u32 == WA_INACTIVE {
                later_close();
            } else {
                with_ui(|u| u.hover_from = None);
            }
            0
        }
        WM_CLOSE => {
            close();
            0
        }
        WM_TIMER => {
            with_ui(|u| {
                if wparam == T_FRAME {
                    return if u.gliding { u.glide() } else { u.invalidate() };
                }
                if wparam == T_HOVER {
                    unsafe { KillTimer(hwnd, T_HOVER) };
                    if let Some(stat) = u.hover.as_ref().and_then(|h| if let Hit::Tile(id) = h { stats::find(id) } else { None }) {
                        u.ask(stat.res, "hover");
                        u.invalidate();
                    }
                    return;
                }
                if let Some((widget, last)) = u.hover_from {
                    if pointer_over(hwnd) || pointer_over(widget) {
                        u.hover_from = Some((widget, Instant::now()));
                    } else if last.elapsed() > u.hover_close {
                        later_close();
                    }
                }
                u.shared.touch();
                if matches!(u.card, Card::Looking(_)) && u.motion != Motion::Off {
                    u.invalidate();
                }
            });
            0
        }
        WM_DATA => {
            with_ui(|u| {
                let seq = u.shared.current().seq;
                if seq != u.seq {
                    u.seq = seq;
                    u.refresh();
                    u.follow_auto();
                    u.invalidate();
                }
            });
            0
        }
        WM_ANSWER => {
            with_ui(|u| {
                if let Some((ticket, answer)) = ANSWER.lock().unwrap().take()
                    && ticket == u.ticket
                {
                    match answer {
                        Ok(v) => u.show_insight(&v),
                        Err(e) => u.card = Card::Error(e),
                    }
                    u.invalidate();
                }
            });
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = at();
            with_ui(|u| u.pointer_moved(x, y));
            0
        }
        WM_MOUSELEAVE => {
            with_ui(|u| {
                unsafe { KillTimer(hwnd, T_HOVER) };
                u.hover = None;
                u.invalidate();
            });
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = at();
            let done = with_ui(|u| {
                u.focus = None;
                let done = u.hit_at(x, y).is_some_and(|h| u.activate(h));
                u.invalidate();
                done
            });
            if done == Some(true) {
                later_close();
            }
            0
        }
        WM_MOUSEWHEEL => {
            let (x, y) = at();
            let mut p = POINT { x, y };
            unsafe { ScreenToClient(hwnd, &mut p) };
            with_ui(|u| u.wheel((wparam >> 16) as u16 as i16 as i32, p.x, p.y));
            0
        }
        WM_SETCURSOR if (lparam & 0xFFFF) as u32 == HTCLIENT => {
            let hand = with_ui(|u| u.hover.is_some()).unwrap_or(false);
            unsafe { SetCursor(LoadCursorW(null_mut(), if hand { IDC_HAND } else { IDC_ARROW })) };
            1
        }
        WM_KEYDOWN => {
            let key = wparam as u16;
            if key == VK_ESCAPE {
                later_close();
            } else if key == VK_TAB {
                let back = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
                with_ui(|u| {
                    let n = u.hits.len();
                    if n > 0 {
                        u.focus = Some(match u.focus {
                            None => if back { n - 1 } else { 0 },
                            Some(i) => (i + if back { n - 1 } else { 1 }) % n,
                        });
                        u.invalidate();
                    }
                });
            } else if key == VK_RETURN || key == VK_SPACE {
                let done = with_ui(|u| {
                    let hit = u.focus.and_then(|i| u.hits.get(i)).map(|h| h.1.clone());
                    let done = hit.is_some_and(|h| u.activate(h));
                    u.invalidate();
                    done
                });
                if done == Some(true) {
                    later_close();
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// True when the pointer is on (or just beside) a window.
fn pointer_over(hwnd: HWND) -> bool {
    let (mut p, mut r): (POINT, RECT) = unsafe { (zeroed(), zeroed()) };
    let known = unsafe { GetCursorPos(&mut p) != 0 && GetWindowRect(hwnd, &mut r) != 0 };
    known
        && p.x >= r.left - 10
        && p.x < r.right + 10
        && p.y >= r.top - 10
        && p.y < r.bottom + 10
}

/// Asks the AI about the whole machine in the open popup.
pub fn ask() {
    with_ui(|u| {
        u.ask("overall", "manual");
        u.invalidate();
    });
}

/// A click on the widget while the popup is up only because the pointer rested there: keep
/// it open like any other. False when it was not open that way.
pub fn pin() -> bool {
    let hwnd = with_ui(|u| u.hover_from.take().map(|_| u.hwnd)).flatten();
    if let Some(h) = hwnd {
        unsafe { SetForegroundWindow(h) };
    }
    hwnd.is_some()
}

/// The window class is set up on first use.
fn prepare() -> Vec<u16> {
    crate::paint::start();
    static ONCE: std::sync::Once = std::sync::Once::new();
    let class = wide("SentioPopup");
    ONCE.call_once(|| unsafe {
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(window_proc);
        wc.hInstance = GetModuleHandleW(null());
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
    });
    class
}

/// Work area of the monitor showing `point`.
fn work_area(point: POINT) -> RECT {
    let mut info: MONITORINFO = unsafe { zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    unsafe { GetMonitorInfoW(MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY), &mut info) };
    info.rcWork
}

/// True while the popup is up, or was until a moment ago: pressing the tray icon takes
/// the focus away (which closes it) before the click arrives, and that click means "close".
pub fn is_open() -> bool {
    UI.with(|u| u.borrow().is_some()) || CLOSED.get().is_some_and(|t| t.elapsed() < Duration::from_millis(500))
}

/// Closes the popup and gives its memory back. False when it was not open.
pub fn close() -> bool {
    let Some(ui) = UI.with(|u| u.try_borrow_mut().ok().and_then(|mut u| u.take())) else { return false };
    let hwnd = ui.hwnd;
    WINDOW.store(0, Ordering::Relaxed);
    drop(ui);
    unsafe { DestroyWindow(hwnd) };
    CLOSED.set(Some(Instant::now()));
    crate::win::trim_working_set();
    true
}

/// The popup's corner for a size: centred on what opened it, never covering it, and inside
/// the work area.
fn position(anchor: Anchor, area: RECT, width: i32, height: i32, margin: i32) -> (i32, i32) {
    let across = |cx: i32| (cx - width / 2).clamp(area.left + margin, (area.right - width - margin).max(area.left + margin));
    let (top, bottom) = (area.top + margin, area.bottom - height - margin);
    match anchor {
        Anchor::Corner => (area.right - width - margin, bottom),
        Anchor::Tray(x, y) => (across(x as i32), if y as i32 <= area.top { top } else { bottom }),
        Anchor::Beside(r, wanted) => {
            let gap = margin / 2;
            let y_beside = ((r.top + r.bottom - height) / 2).clamp(top, bottom.max(top));
            // Where each side would put it, and whether it fits there.
            let at = |side: Side| match side {
                Side::Above => ((across((r.left + r.right) / 2), (r.top - gap - height).min(bottom)), r.top - gap - height >= area.top),
                Side::Below => ((across((r.left + r.right) / 2), (r.bottom + gap).max(top)), r.bottom + gap + height <= area.bottom),
                Side::Left => ((r.left - gap - width, y_beside), r.left - gap - width >= area.left),
                _ => ((r.right + gap, y_beside), r.right + gap + width <= area.right),
            };
            let roomier = if area.right - r.right >= r.left - area.left { Side::Right } else { Side::Left };
            let order = [wanted, Side::Above, Side::Below, roomier];
            let fits = order.into_iter().filter(|s| *s != Side::Auto).map(at).find(|x| x.1);
            let (x, y) = fits.unwrap_or_else(|| at(roomier)).0;
            (x.clamp(area.left, (area.right - width).max(area.left)), y)
        }
    }
}

/// The popup as Settings shows it: a bitmap file, drawn by the same code from the live
/// numbers. `room` is the height of the screen it would open on.
pub fn preview(shared: &Arc<Shared>, set: crate::config::UiConfig, room: f32, scale: f32) -> Option<Vec<u8>> {
    crate::paint::start();
    let mut ui = Ui::new(null_mut(), shared, scale);
    ui.trial = Some(set);
    ui.refresh();
    ui.follow_auto();
    ui.card_in = 1.0;
    ui.list_h = list_height(ui.rest_height(), room);
    ui.size = ((W * scale).round() as i32, (ui.content_height().min(room) * scale).round() as i32);
    let mut c = Canvas::new(ui.size.0, ui.size.1)?;
    ui.draw(&mut c);
    Some(c.bmp())
}

/// Opens the popup, always inside the work area. `hovered` is the widget the pointer rested
/// on: the popup then opens without taking the keyboard.
pub fn show(shared: &Arc<Shared>, anchor: Anchor, hovered: Option<HWND>) {
    close();
    let class = prepare();
    let point = match anchor {
        Anchor::Corner => POINT { x: 0, y: 0 },
        Anchor::Tray(x, y) => POINT { x: x as i32, y: y as i32 },
        Anchor::Beside(r, _) => POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 },
    };
    let area = work_area(point);
    let title = wide("Sentio");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            if matches!(anchor, Anchor::Corner) { area.right - 1 } else { point.x.clamp(area.left, area.right - 1) },
            area.bottom - 1,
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
    shared.touch();
    let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
    let mut ui = Box::new(Ui::new(hwnd, shared, scale));
    ui.hover_from = hovered.map(|w| (w, Instant::now()));
    ui.refresh();
    ui.follow_auto();
    ui.card_in = 1.0;
    ui.mode_x = mode_left(ui.mode as usize);
    let margin = (12.0 * scale) as i32;
    let width = (W * scale).round() as i32;
    let room = (area.bottom - area.top - 2 * margin) as f32 / scale;
    ui.list_h = list_height(ui.rest_height(), room);
    let height = ((ui.content_height() * scale).round() as i32).min(area.bottom - area.top - 2 * margin);
    ui.size = (width, height);
    let (x, y) = position(anchor, area, width, height, margin);
    UI.with(|u| *u.borrow_mut() = Some(ui));
    WINDOW.store(hwnd as isize, Ordering::Relaxed);
    CLOSED.set(None);

    unsafe {
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
        // Windows' own acrylic behind whatever is not painted opaque; no open or close fade.
        set_attribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &1i32);
        set_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_TRANSIENTWINDOW);
        DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 });
        if hovered.is_some() {
            // Not active, but the glass should look as if it were.
            SendMessageW(hwnd, WM_NCACTIVATE, 1, 0);
        }
        ShowWindow(hwnd, if hovered.is_some() { SW_SHOWNOACTIVATE } else { SW_SHOW });
        UpdateWindow(hwnd);
        if hovered.is_none() {
            SetForegroundWindow(hwnd);
        }
        SetTimer(hwnd, T_REFRESH, 200, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_beside_the_widget() {
        let area = RECT { left: 0, top: 0, right: 1920, bottom: 1032 };
        let on = |side, l, t, r, b| position(Anchor::Beside(RECT { left: l, top: t, right: r, bottom: b }, side), area, 400, 742, 12);
        let at = |l, t, r, b| on(Side::Auto, l, t, r, b);
        // a chosen side is used when there is room for it
        assert_eq!(on(Side::Left, 1500, 1000, 1700, 1028), (1094, 278));
        assert_eq!(on(Side::Left, 100, 1000, 300, 1028), at(100, 1000, 300, 1028));
        // on the taskbar: above it, inside the work area
        assert_eq!(at(1500, 1038, 1700, 1074), (1400, 278));
        // near the top: below
        assert_eq!(at(100, 20, 300, 56), (12, 62));
        // in the middle: beside, on the roomier side, never on top of the widget
        assert_eq!(at(300, 500, 500, 536).0, 506);
        assert_eq!(at(1400, 500, 1600, 536).0, 994);
    }

    #[test]
    fn any_number_of_tiles_fits() {
        for n in 1..=stats::ALL.len() {
            let (at, h) = tile_places(n);
            assert_eq!(at.len(), n);
            for (i, r) in at.iter().enumerate() {
                assert!(r.x >= PAD - 0.01 && r.x + r.w <= PAD + INNER + 0.01 && r.y >= TOP && r.y + r.h <= TOP + h + 0.01, "{n} {i}");
                assert!(r.w >= 85.0, "{n}: too narrow");
                let apart = |o: &R| o.x >= r.x + r.w || r.x >= o.x + o.w || o.y >= r.y + r.h || r.y >= o.y + o.h;
                assert!(at[..i].iter().all(apart), "{n} {i} overlaps");
            }
        }
        // five rows of apps when there is room, never fewer than three
        assert_eq!((list_height(560.0, 1000.0), list_height(800.0, 950.0), list_height(900.0, 700.0)), (183.0, 146.0, 109.0));
    }

    #[test]
    fn the_ai_text_keeps_every_word() {
        crate::paint::start();
        let mut c = Canvas::new(1, 1).unwrap();
        let parts = [
            ("RAM is 92% full; Claude Code holds 14.2 GB".to_string(), b'h'),
            ("node (vite) uses 3.1 GB in sentio, up 1.2 GB in ten minutes.".to_string(), b'p'),
            ("Close the two idle dev servers on ports 5173 and 5174".to_string(), b'a'),
        ];
        let (runs, height) = lay_out(&mut c, &parts, 332.0);
        let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let (drawn, given): (Vec<_>, Vec<_>) = (runs.iter().flat_map(|r| words(&r.text)).filter(|w| w != "→").collect(), parts.iter().flat_map(|p| words(&p.0)).collect());
        assert_eq!(drawn, given);
        assert!(runs.iter().any(|r| r.text == "3.1 GB" && r.ink == Ink::Strong));
        for r in &runs {
            assert!(r.y + r.px <= height && r.x + c.measure(&r.text, r.face, r.px, 2000.0, false).0 <= 333.0, "{}", r.text);
        }
    }

    #[test]
    fn keys_survive_the_address() {
        assert_eq!(encode("Claude Code & co"), "Claude%20Code%20%26%20co");
    }
}
