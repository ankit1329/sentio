//! The popup: a native window over Windows' acrylic, drawn with GDI+. It lives in the
//! tray thread and exists only while it is open, so it costs a few megabytes and nothing
//! at all once closed. Every section has one fixed size, so nothing moves under the pointer.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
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

const THEMES: &str = include_str!("ui/themes.css");
const W: f32 = 400.0;
const PAD: f32 = 16.0;
const INNER: f32 = W - 2.0 * PAD;
const PARGB32: i32 = 0x000E_200B;
const T_REFRESH: usize = 1;
const T_HOVER: usize = 2;
const WM_ANSWER: u32 = WM_APP + 1;

const CALM: u32 = 0xFF3EE6B0;
const BUSY: u32 = 0xFFFFD166;
const STRAINED: u32 = 0xFFFF9F43;
const CRITICAL: u32 = 0xFFFF4D6D;
const ICE: u32 = 0xFF6BE4FF;
const IRIS: u32 = 0xFF8C7BFF;
const ORCHID: u32 = 0xFFE07BFF;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn alpha(color: u32, a: f32) -> u32 {
    (((a.clamp(0.0, 1.0) * 255.0) as u32) << 24) | (color & 0x00FF_FFFF)
}

fn state_color(state: &str) -> u32 {
    match state {
        "calm" => CALM,
        "busy" => BUSY,
        "strained" => STRAINED,
        "critical" => CRITICAL,
        _ => 0xFFF5F5FB,
    }
}

fn level_color(level: &str) -> u32 {
    match level {
        "crit" => CRITICAL,
        "warn" => STRAINED,
        _ => IRIS,
    }
}

fn load_color(p: f64, busy: f64, strained: f64, critical: f64) -> u32 {
    if p >= critical {
        CRITICAL
    } else if p >= strained {
        STRAINED
    } else if p >= busy {
        BUSY
    } else {
        CALM
    }
}

// ================================================================== themes

#[derive(Clone, Copy, Default, PartialEq)]
struct Theme {
    bg: u32,
    text: u32,
    dim: u32,
    accent: u32,
    tile: u32,
    tile_hover: u32,
    track: u32,
    rim: u32,
    rim_top: u32,
    insight: u32,
    glow_a: u32,
    glow_b: u32,
    sheen: u32,
    dark: bool,
}

/// `#RRGGBB` or `rgba(r,g,b,a)` as 0xAARRGGBB.
fn css_color(v: &str) -> Option<u32> {
    let v = v.trim();
    if let Some(hex) = v.strip_prefix('#') {
        return u32::from_str_radix(hex, 16).ok().map(|c| 0xFF00_0000 | c);
    }
    let mut p = v.strip_prefix("rgba(")?.strip_suffix(')')?.split(',').map(str::trim);
    let mut channel = || p.next()?.parse::<f32>().ok();
    let (r, g, b, a) = (channel()?, channel()?, channel()?, channel()?);
    Some(alpha(((r as u32) << 16) | ((g as u32) << 8) | b as u32, a))
}

/// The same file the dashboard uses, so a theme looks alike in both.
fn theme(name: &str) -> Theme {
    let marker = format!("html[data-theme={name}]{{");
    let start = THEMES.find(&marker).or_else(|| THEMES.find("html[data-theme=night]{"));
    let block = start.and_then(|i| THEMES[i..].split_once('{')).and_then(|(_, rest)| rest.split_once('}')).map(|x| x.0);
    let vars: HashMap<&str, &str> = block
        .unwrap_or("")
        .split(';')
        .filter_map(|d| d.trim().split_once(':'))
        .collect();
    let c = |k: &str| vars.get(k).and_then(|v| css_color(v)).unwrap_or(0);
    Theme {
        bg: c("--bg"),
        text: c("--text"),
        dim: c("--dim"),
        accent: c("--accent"),
        tile: c("--tile"),
        tile_hover: c("--tile-hover"),
        track: c("--track"),
        rim: c("--rim"),
        rim_top: c("--rim-top"),
        insight: c("--insight"),
        glow_a: c("--glowA"),
        glow_b: c("--glowB"),
        sheen: c("--sheen"),
        dark: vars.get("color-scheme") != Some(&"light"),
    }
}

// ================================================================== drawing

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Face {
    Sans,
    Semi,
    Mono,
    MonoBold,
    Icons,
}

const LEFT: u8 = 0;
const CENTER: u8 = 1;
const RIGHT: u8 = 2;

#[derive(Clone, Copy)]
struct R {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl R {
    fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// The off-screen bitmap a frame is drawn into, with the fonts made for it.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    image: *mut GpBitmap,
    g: *mut GpGraphics,
    size: (i32, i32),
    bits: *mut u32,
    /// The wash and soft lights for one theme, kept because drawing them costs far more
    /// than everything on top.
    backdrop: Option<(Theme, Vec<u32>)>,
    fonts: HashMap<(Face, u32), (*mut GpFontFamily, *mut GpFont)>,
}

impl Canvas {
    fn new(w: i32, h: i32) -> Option<Canvas> {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h; // top-down
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits: *mut c_void = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            SelectObject(dc, bitmap as _);
            let mut image = null_mut();
            GdipCreateBitmapFromScan0(w, h, w * 4, PARGB32, bits as *const u8, &mut image);
            let mut g = null_mut();
            GdipGetImageGraphicsContext(image as *mut GpImage, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);
            Some(Canvas { dc, bitmap, image, g, size: (w, h), bits: bits as *mut u32, backdrop: None, fonts: HashMap::new() })
        }
    }

    /// Starts a frame: the backdrop, copied if it was drawn for this theme before.
    fn background(&mut self, t: Theme, scale: f32, height: f32) {
        let pixels = self.size.0 as usize * self.size.1 as usize;
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            if let Some((_, saved)) = self.backdrop.as_ref().filter(|b| b.0 == t) {
                std::ptr::copy_nonoverlapping(saved.as_ptr(), self.bits, pixels);
                GdipScaleWorldTransform(self.g, scale, scale, MatrixOrderPrepend);
                return;
            }
            GdipGraphicsClear(self.g, 0);
            GdipScaleWorldTransform(self.g, scale, scale, MatrixOrderPrepend);
        }
        // a wash of the theme over the acrylic, with two soft lights and a sheen
        self.fill(R::new(0.0, 0.0, W, height), 0.0, alpha(t.bg, 0.45));
        self.glow(50.0, 30.0, 190.0, t.glow_a);
        self.glow(370.0, height - 20.0, 210.0, t.glow_b);
        self.glow(100.0, -74.0, 260.0, t.sheen);
        unsafe { GdipFlush(self.g, FlushIntentionSync) };
        self.backdrop = Some((t, unsafe { std::slice::from_raw_parts(self.bits, pixels) }.to_vec()));
    }

    fn brush(&self, color: u32, f: impl FnOnce(*mut GpBrush)) {
        let mut b = null_mut();
        unsafe {
            GdipCreateSolidFill(color, &mut b);
            f(b as *mut GpBrush);
            GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    fn pen(&self, color: u32, width: f32, f: impl FnOnce(*mut GpPen)) {
        let mut p = null_mut();
        unsafe {
            GdipCreatePen1(color, width, UnitWorld, &mut p);
            GdipSetPenLineCap197819(p, LineCapRound, LineCapRound, 0);
            GdipSetPenLineJoin(p, LineJoinRound);
            f(p);
            GdipDeletePen(p);
        }
    }

    fn round_path(&self, r: R, radius: f32, f: impl FnOnce(*mut GpPath)) {
        let d = (radius * 2.0).min(r.w).min(r.h).max(0.1);
        let mut path = null_mut();
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathArc(path, r.x, r.y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, r.x + r.w - d, r.y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, r.x + r.w - d, r.y + r.h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, r.x, r.y + r.h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
            f(path);
            GdipDeletePath(path);
        }
    }

    fn fill(&self, r: R, radius: f32, color: u32) {
        self.round_path(r, radius, |p| self.brush(color, |b| unsafe { _ = GdipFillPath(self.g, b, p) }));
    }

    fn stroke(&self, r: R, radius: f32, color: u32, width: f32) {
        self.round_path(r, radius, |p| self.pen(color, width, |pen| unsafe { _ = GdipDrawPath(self.g, pen, p) }));
    }

    fn dot(&self, cx: f32, cy: f32, radius: f32, color: u32) {
        self.brush(color, |b| unsafe { _ = GdipFillEllipse(self.g, b, cx - radius, cy - radius, radius * 2.0, radius * 2.0) });
    }

    /// A soft light: `color` in the middle fading to nothing at `radius`.
    fn glow(&self, cx: f32, cy: f32, radius: f32, color: u32) {
        unsafe {
            let mut path = null_mut();
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathEllipse(path, cx - radius, cy - radius, radius * 2.0, radius * 2.0);
            let mut brush = null_mut();
            GdipCreatePathGradientFromPath(path, &mut brush);
            GdipSetPathGradientCenterColor(brush, color);
            let (edge, mut n) = (color & 0x00FF_FFFF, 1);
            GdipSetPathGradientSurroundColorsWithCount(brush, &edge, &mut n);
            GdipSetPathGradientFocusScales(brush, 0.3, 0.3);
            GdipFillPath(self.g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
            GdipDeletePath(path);
        }
    }

    fn font(&mut self, face: Face, px: f32) -> *mut GpFont {
        let key = (face, (px * 10.0) as u32);
        if let Some(&(_, f)) = self.fonts.get(&key) {
            return f;
        }
        let names: &[&str] = match face {
            Face::Sans => &["Segoe UI"],
            Face::Semi => &["Segoe UI Semibold", "Segoe UI"],
            Face::Mono | Face::MonoBold => &["Cascadia Mono", "Consolas"],
            Face::Icons => &["Segoe Fluent Icons", "Segoe MDL2 Assets"],
        };
        let style = if face == Face::MonoBold { FontStyleBold } else { 0 };
        let mut family = null_mut();
        let mut font = null_mut();
        unsafe {
            for name in names {
                if GdipCreateFontFamilyFromName(wide(name).as_ptr(), null_mut(), &mut family) == 0 {
                    break;
                }
            }
            GdipCreateFont(family, px, style, UnitPixel, &mut font);
        }
        self.fonts.insert(key, (family, font));
        font
    }

    fn format(&self, wrap: bool, align: u8, f: impl FnOnce(*const GpStringFormat)) {
        unsafe {
            let mut base = null_mut();
            GdipStringFormatGetGenericTypographic(&mut base);
            let mut format = null_mut();
            GdipCloneStringFormat(base, &mut format);
            let flags = StringFormatFlagsLineLimit | StringFormatFlagsMeasureTrailingSpaces | if wrap { 0 } else { StringFormatFlagsNoWrap };
            GdipSetStringFormatFlags(format, flags);
            GdipSetStringFormatTrimming(format, if wrap { StringTrimmingEllipsisWord } else { StringTrimmingEllipsisCharacter });
            GdipSetStringFormatAlign(format, align as i32);
            f(format);
            GdipDeleteStringFormat(format);
        }
    }

    /// (width, height) `s` takes when wrapped to `max` (or on one line).
    fn measure(&mut self, s: &str, face: Face, px: f32, max: f32, wrap: bool) -> (f32, f32) {
        let font = self.font(face, px);
        let text = wide(s);
        let layout = RectF { X: 0.0, Y: 0.0, Width: max, Height: 2000.0 };
        let mut out: RectF = unsafe { zeroed() };
        let g = self.g;
        self.format(wrap, LEFT, |f| unsafe {
            _ = GdipMeasureString(g, text.as_ptr(), -1, font, &layout, f, &mut out, null_mut(), null_mut());
        });
        (out.Width, out.Height)
    }

    /// Text that ends in "…" when it does not fit `r`.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, s: &str, face: Face, px: f32, color: u32, r: R, wrap: bool, align: u8) {
        let font = self.font(face, px);
        let text = wide(s);
        let layout = RectF { X: r.x, Y: r.y, Width: r.w, Height: r.h };
        let g = self.g;
        self.format(wrap, align, |f| {
            self.brush(color, |b| unsafe { _ = GdipDrawString(g, text.as_ptr(), -1, font, &layout, f, b) });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn line_text(&mut self, s: &str, face: Face, px: f32, color: u32, x: f32, y: f32, w: f32) {
        self.text(s, face, px, color, R::new(x, y, w, px * 1.6), false, LEFT);
    }

    fn clip(&self, r: Option<R>) {
        unsafe {
            match r {
                Some(r) => _ = GdipSetClipRect(self.g, r.x, r.y, r.w, r.h, CombineModeReplace),
                None => _ = GdipResetClip(self.g),
            }
        }
    }

    /// The logo: two arcs forming an S around a core in the state's colour.
    fn mark(&self, x: f32, y: f32, size: f32, core: u32) {
        let s = size / 512.0;
        let at = |px: f32, py: f32| PointF { X: x + px * s, Y: y + py * s };
        unsafe {
            let mut brush = null_mut();
            GdipCreateLineBrush(&at(173.0, 48.0), &at(339.0, 464.0), ICE, ORCHID, WrapModeTileFlipXY, &mut brush);
            let (colors, stops) = ([ICE, IRIS, ORCHID], [0.0f32, 0.52, 1.0]);
            GdipSetLinePresetBlend(brush, colors.as_ptr(), stops.as_ptr(), 3);
            let mut pen = null_mut();
            GdipCreatePen2(brush as *mut GpBrush, 58.0 * s, UnitWorld, &mut pen);
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, 0);
            let d = 208.0 * s;
            GdipDrawArc(self.g, pen, x + 152.0 * s, y + 48.0 * s, d, d, -38.0, -198.0);
            GdipDrawArc(self.g, pen, x + 152.0 * s, y + 256.0 * s, d, d, 142.0, -198.0);
            GdipDeletePen(pen);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        self.dot(x + 256.0 * s, y + 256.0 * s, 40.0 * s, core);
    }

    /// A small history graph of values 0..100.
    fn spark(&self, values: &VecDeque<f32>, r: R, color: u32) {
        if values.len() < 2 {
            return;
        }
        let n = values.len() - 1;
        let mut pts: Vec<PointF> = values
            .iter()
            .enumerate()
            .map(|(i, v)| PointF { X: r.x + i as f32 / n as f32 * r.w, Y: r.y + r.h - (v / 100.0).clamp(0.0, 1.0) * (r.h - 2.0) - 1.0 })
            .collect();
        self.pen(color, 1.4, |pen| unsafe { _ = GdipDrawLines(self.g, pen, pts.as_ptr(), pts.len() as i32) });
        pts.push(PointF { X: r.x + r.w, Y: r.y + r.h });
        pts.push(PointF { X: r.x, Y: r.y + r.h });
        unsafe {
            let mut brush = null_mut();
            let (top, bottom) = (PointF { X: r.x, Y: r.y - 1.0 }, PointF { X: r.x, Y: r.y + r.h + 1.0 });
            GdipCreateLineBrush(&top, &bottom, alpha(color, 0.33), alpha(color, 0.0), WrapModeTileFlipXY, &mut brush);
            GdipFillPolygon(self.g, brush as *mut GpBrush, pts.as_ptr(), pts.len() as i32, FillModeAlternate);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
    }

    /// The four-pointed star on the Ask button.
    fn star(&self, cx: f32, cy: f32, radius: f32, color: u32) {
        let pts: Vec<PointF> = (0..8)
            .map(|i| {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let r = if i % 2 == 0 { radius } else { radius * 0.3 };
                PointF { X: cx + r * a.sin(), Y: cy - r * a.cos() }
            })
            .collect();
        self.pen(color, 1.3, |pen| unsafe {
            _ = GdipDrawLines(self.g, pen, [&pts[..], &pts[..1]].concat().as_ptr(), 9);
        });
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            for (family, font) in self.fonts.values() {
                GdipDeleteFont(*font);
                GdipDeleteFontFamily(*family);
            }
            GdipDeleteGraphics(self.g);
            GdipDisposeImage(self.image as *mut GpImage);
            DeleteDC(self.dc);
            DeleteObject(self.bitmap as _);
        }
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
    Ask,
}

enum Card {
    /// The last automatic insight, or a hint.
    Default,
    NoCredentials,
    Looking(String),
    Insight { who: String, headline: String, points: Vec<String>, actions: Vec<String> },
    Error(String),
}

/// What a worker thread brought back from Claude, and for which question.
static ANSWER: Mutex<Option<(u64, Result<Value, String>)>> = Mutex::new(None);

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
    rings: [VecDeque<f32>; 4],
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

/// The disk doing worst: busy time and latency together.
fn worst_disk(system: &Value) -> (f64, f64) {
    system["disks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| (num(&d["active"]), num(&d["latency_ms"])))
        .max_by(|a, b| (a.0 + a.1 * 2.0).total_cmp(&(b.0 + b.1 * 2.0)))
        .unwrap_or((0.0, 0.0))
}

impl Ui {
    fn ai_on(&self) -> bool {
        self.view["ai"]["enabled"].as_bool().unwrap_or(false)
    }

    fn content_height(&self) -> f32 {
        if self.ai_on() { 742.0 } else { 544.0 }
    }

    fn refresh(&mut self) {
        let n = self.shared.cfg().top_n;
        self.view = self.shared.view(self.mode, n);
        let ui = &self.view["ui"];
        if txt(&ui["theme"]) != self.theme_name {
            self.theme_name = txt(&ui["theme"]).to_string();
            self.theme = theme(&self.theme_name);
            let dark: i32 = self.theme.dark.into();
            set_attribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark);
        }
    }

    /// One point on each tile's graph.
    fn record(&mut self) {
        let s = &self.view["system"];
        let (active, latency) = worst_disk(s);
        let values = [
            num(&s["cpu"]["util"]),
            num(&s["mem"]["commit"]) / num(&s["mem"]["commit_limit"]).max(1.0) * 100.0,
            active.max((latency * 2.0).min(100.0)),
            num(&s["gpu"]["util"]),
        ];
        for (ring, v) in self.rings.iter_mut().zip(values) {
            ring.push_back(v as f32);
            if ring.len() > 60 {
                ring.pop_front();
            }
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

    /// Network and Paging have no tile; their button shows only when there is something in it.
    fn busy_enough(&self, res: &str) -> bool {
        num(&self.view["tops"][res][0]["value"]) >= if res == "net" { 10.0 } else { 20.0 }
    }

    fn add_hit(&mut self, r: R, hit: Hit) -> bool {
        let hot = self.hover.as_ref() == Some(&hit);
        self.hits.push((r, hit));
        hot
    }

    // ------------------------------------------------------------ one frame

    fn draw(&mut self, c: &mut Canvas) {
        let t = self.theme;
        let height = self.size.1 as f32 / self.scale;
        self.page_max = (self.content_height() - height).max(0.0);
        self.page_scroll = self.page_scroll.min(self.page_max);
        self.hits.clear();
        unsafe {
            GdipResetWorldTransform(c.g);
            c.clip(None);
        }
        c.background(t, self.scale, height);
        unsafe { GdipTranslateWorldTransform(c.g, 0.0, -self.page_scroll, MatrixOrderPrepend) };

        self.draw_header(c);
        self.draw_tiles(c);
        self.draw_finding(c, R::new(PAD, 176.0, INNER, 52.0));
        self.draw_modes(c, 240.0);
        self.draw_list(c);
        let mut y = 513.0;
        if self.ai_on() {
            self.draw_card(c, R::new(PAD, y, INNER, 136.0));
            y += 148.0;
            let r = R::new(PAD, y, INNER, 38.0);
            let hot = self.add_hit(r, Hit::Ask);
            c.fill(r, 12.0, t.insight);
            if hot {
                c.fill(r, 12.0, t.insight);
            }
            c.stroke(r, 12.0, alpha(IRIS, if hot { 0.8 } else { 0.45 }), 1.0);
            let label = "Ask Claude what matters";
            let (w, _) = c.measure(label, Face::Semi, 13.0, INNER, false);
            let x = PAD + (INNER - w - 22.0) / 2.0;
            c.star(x + 7.0, y + 19.0, 7.0, t.text);
            c.line_text(label, Face::Semi, 13.0, t.text, x + 22.0, y + 10.0, w + 8.0);
            y += 50.0;
        }
        // footer
        let me = &self.view["me"];
        c.dot(PAD + 5.0, y + 8.0, 3.0, CALM);
        let foot = format!("Sentio {:.1}% · {} · {} processes", num(&me["cpu"]), bytes(num(&me["private"])), num(&self.view["processes"]));
        c.line_text(&foot, Face::Mono, 11.0, t.dim, PAD + 14.0, y + 1.0, 270.0);
        c.text(txt(&self.view["ui"]["hotkey"]), Face::Mono, 11.0, t.dim, R::new(PAD + 200.0, y + 1.0, INNER - 202.0, 17.0), false, RIGHT);

        // keyboard focus, then the rim above everything
        if let Some((r, _)) = self.focus.and_then(|i| self.hits.get(i)) {
            c.stroke(R::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), 11.0, t.accent, 2.0);
        }
        unsafe { GdipTranslateWorldTransform(c.g, 0.0, self.page_scroll, MatrixOrderPrepend) };
        c.clip(None);
        c.stroke(R::new(0.5, 0.5, W - 1.0, height - 1.0), 8.0, t.rim, 1.0);
        c.fill(R::new(8.0, 0.5, W - 16.0, 1.0), 0.0, t.rim_top);
    }

    fn draw_header(&mut self, c: &mut Canvas) {
        let t = self.theme;
        let h = self.view["headline"].clone();
        let state = txt(&h["state"]);
        c.mark(PAD, 20.0, 46.0, state_color(state));
        let text = match txt(&h["text"]) {
            "" => "Sensing…",
            s => s,
        };
        let (x, w) = (74.0, 222.0);
        let (_, th) = c.measure(text, Face::Semi, 15.0, w, true);
        let th = th.min(40.0);
        let top = PAD + (54.0 - 13.0 - th) / 2.0;
        c.line_text(&state.to_uppercase(), Face::MonoBold, 11.0, state_color(state), x, top, w);
        c.text(text, Face::Semi, 15.0, t.text, R::new(x, top + 13.0, w, 41.0), true, LEFT);

        for (bx, hit) in [(304.0, Hit::Dashboard), (350.0, Hit::Settings)] {
            let r = R::new(bx, 26.0, 34.0, 34.0);
            let gear = hit == Hit::Settings;
            let hot = self.add_hit(r, hit);
            if hot {
                c.fill(r, 10.0, t.tile_hover);
                c.stroke(r, 10.0, t.rim, 1.0);
            }
            let color = if hot { t.text } else { t.dim };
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
        let s = self.view["system"].clone();
        let cpu = num(&s["cpu"]["util"]);
        let commit = num(&s["mem"]["commit"]) / num(&s["mem"]["commit_limit"]).max(1.0) * 100.0;
        let (active, latency) = worst_disk(&s);
        let gpu = num(&s["gpu"]["util"]);
        let tiles = [
            ("CPU", "cpu", format!("{cpu:.0}"), "%", cpu, load_color(cpu, 50.0, 75.0, 95.0)),
            ("Memory", "memory", format!("{commit:.0}"), "%", commit, load_color(commit, 70.0, 85.0, 95.0)),
            (
                "Disk",
                "io",
                if latency < 10.0 { format!("{latency:.1}") } else { format!("{latency:.0}") },
                "ms",
                active.max((latency * 2.0).min(100.0)),
                load_color(active.max(latency * 2.0), 50.0, 75.0, 95.0),
            ),
            ("GPU", "gpu", format!("{gpu:.0}"), "%", gpu, load_color(gpu, 60.0, 85.0, 97.0)),
        ];
        let tab = self.tab();
        for (i, (label, res, value, unit, pct, color)) in tiles.into_iter().enumerate() {
            let r = R::new(PAD + i as f32 * 94.0, 82.0, 86.0, 82.0);
            let hot = self.add_hit(r, Hit::Tile(res));
            c.fill(r, 14.0, if hot || tab == res { t.tile_hover } else { t.tile });
            if tab == res {
                c.stroke(r, 14.0, t.accent, 1.0);
            }
            c.line_text(label, Face::Sans, 11.0, t.dim, r.x + 9.0, r.y + 7.0, 70.0);
            let (w, _) = c.measure(&value, Face::MonoBold, 17.0, 80.0, false);
            c.line_text(&value, Face::MonoBold, 17.0, t.text, r.x + 9.0, r.y + 25.0, 70.0);
            c.line_text(unit, Face::Sans, 11.0, t.dim, r.x + 11.0 + w, r.y + 30.0, 24.0);
            let track = R::new(r.x + 9.0, r.y + 49.0, 68.0, 4.0);
            c.fill(track, 2.0, t.track);
            c.fill(R::new(track.x, track.y, track.w * (pct.clamp(2.0, 100.0) as f32) / 100.0, 4.0), 2.0, color);
            c.spark(&self.rings[i], R::new(r.x + 9.0, r.y + 58.0, 68.0, 18.0), color);
        }
    }

    /// One line for the worst finding; the rest are counted and listed on the dashboard.
    fn draw_finding(&mut self, c: &mut Canvas, r: R) {
        let t = self.theme;
        let hot = self.add_hit(r, Hit::Finding);
        c.fill(r, 12.0, if hot { t.tile_hover } else { t.tile });
        let findings = self.view["findings"].as_array().cloned().unwrap_or_default();
        let Some(f) = findings.first() else {
            c.dot(r.x + 14.0, r.y + 26.0, 4.0, CALM);
            c.line_text("Nothing needs attention", Face::Sans, 12.5, t.dim, r.x + 27.0, r.y + 17.0, 300.0);
            return;
        };
        c.dot(r.x + 14.0, r.y + 26.0, 4.0, level_color(txt(&f["level"])));
        let mut w = r.w - 37.0;
        if findings.len() > 1 {
            let chip = format!("+{} more", findings.len() - 1);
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
        c.fill(R::new(PAD, y, INNER, 36.0), 12.0, t.tile);
        let w = (INNER - 10.0) / 3.0;
        for (i, (mode, label)) in [(Mode::App, "Apps"), (Mode::Project, "Projects"), (Mode::Process, "Processes")].into_iter().enumerate() {
            let r = R::new(PAD + 3.0 + i as f32 * (w + 2.0), y + 3.0, w, 30.0);
            let on = self.mode == mode;
            let hot = self.add_hit(r, Hit::Mode(mode));
            if on {
                c.fill(r, 9.0, t.tile_hover);
                c.fill(R::new(r.x + 8.0, r.y, r.w - 16.0, 1.0), 0.0, t.rim_top);
            }
            let color = if on || hot { t.text } else { t.dim };
            c.text(label, Face::Semi, 12.0, color, R::new(r.x, r.y + 6.5, r.w, 20.0), false, CENTER);
        }
    }

    fn draw_list(&mut self, c: &mut Canvas) {
        let t = self.theme;
        let tab = self.tab();
        let title = match tab {
            "memory" => "MEMORY",
            "io" => "DISK AND FILE I/O",
            "gpu" => "GPU",
            "faults" => "PAGING",
            "net" => "NETWORK",
            _ => "CPU",
        };
        c.line_text(&format!("TAKING THE MOST {title}"), Face::Semi, 11.0, t.dim, PAD + 2.0, 292.0, 240.0);
        let mut right = PAD + INNER;
        for (res, label) in [("faults", "Paging"), ("net", "Network")] {
            if tab != res && !self.busy_enough(res) {
                continue;
            }
            let (w, _) = c.measure(label, Face::Sans, 11.0, 90.0, false);
            let r = R::new(right - w - 16.0, 290.0, w + 16.0, 21.0);
            right = r.x - 2.0;
            let hot = self.add_hit(r, Hit::More(res));
            if tab == res {
                c.fill(r, 8.0, t.tile_hover);
            }
            c.line_text(label, Face::Sans, 11.0, if tab == res || hot { t.text } else { t.dim }, r.x + 8.0, r.y + 3.0, w + 6.0);
        }

        let view = R::new(PAD, 318.0, INNER, 183.0);
        let items = self.view["tops"][tab].as_array().cloned().unwrap_or_default();
        self.list_at = view;
        self.list_max = (items.len() as f32 * 37.0 - 2.0 - view.h).max(0.0);
        self.list_scroll = self.list_scroll.min(self.list_max);
        if items.is_empty() {
            c.line_text("Nothing measurable right now.", Face::Sans, 12.0, t.dim, view.x + 8.0, view.y + 5.0, 300.0);
            return;
        }
        let width = if self.list_max > 0.0 { view.w - 8.0 } else { view.w };
        c.clip(Some(view));
        for (i, it) in items.iter().enumerate() {
            let y = view.y + i as f32 * 37.0 - self.list_scroll;
            if y + 35.0 <= view.y || y >= view.y + view.h {
                continue;
            }
            let r = R::new(view.x, y, width, 35.0);
            // only the part inside the list can be clicked
            let top = r.y.max(view.y);
            let hot = self.add_hit(R::new(r.x, top, r.w, (r.y + r.h).min(view.y + view.h) - top), Hit::Row(txt(&it["key"]).to_string()));
            if hot {
                c.fill(r, 10.0, t.tile_hover);
                c.text("›", Face::Sans, 14.0, t.dim, R::new(r.x + r.w - 16.0, y + 3.0, 10.0, 20.0), false, LEFT);
            }
            let value = txt(&it["display"]);
            let (vw, _) = c.measure(value, Face::MonoBold, 13.0, 160.0, false);
            c.text(value, Face::MonoBold, 13.0, t.text, R::new(r.x + r.w - 24.0 - vw, y + 6.0, vw + 4.0, 20.0), false, LEFT);
            let count = num(&it["count"]) as u64;
            let chip = (count > 1).then(|| count.to_string());
            let cw = chip.as_ref().map(|s| c.measure(s, Face::Mono, 10.0, 60.0, false).0 + 12.0);
            let room = r.w - 24.0 - vw - 16.0 - cw.map_or(0.0, |w| w + 6.0);
            let label = txt(&it["label"]);
            let (lw, _) = c.measure(label, Face::Sans, 13.0, 600.0, false);
            c.line_text(label, Face::Sans, 13.0, t.text, r.x + 8.0, y + 5.0, room.min(lw + 6.0));
            if let (Some(s), Some(cw)) = (chip, cw) {
                let pill = R::new(r.x + 8.0 + room.min(lw) + 6.0, y + 6.0, cw, 16.0);
                c.fill(pill, 8.0, t.track);
                c.line_text(&s, Face::Mono, 10.0, t.dim, pill.x + 6.0, pill.y + 1.5, cw);
            }
            let bar = R::new(r.x + 8.0, y + 27.0, r.w - 16.0, 3.0);
            c.fill(bar, 1.5, t.track);
            c.fill(R::new(bar.x, bar.y, bar.w * (num(&it["share"]).clamp(0.02, 1.0) as f32), 3.0), 1.5, t.accent);
        }
        c.clip(None);
        scrollbar(c, view, self.list_scroll, self.list_max, t.track);
    }

    /// What Claude said, in a card of one size that scrolls inside.
    fn draw_card(&mut self, c: &mut Canvas, r: R) {
        let t = self.theme;
        let ai = &self.view["ai"];
        let credentials = ai["credentials"].as_bool().unwrap_or(false);
        let hover = ai["hover_insights"].as_bool().unwrap_or(false);
        // (text, face, size, colour, indent, gap above)
        let mut lines: Vec<(String, Face, f32, u32, f32, f32)> = Vec::new();
        let body = |s: &str, color| (s.to_string(), Face::Sans, 12.5, color, 0.0, 0.0);
        let mut link = false;
        let who = match &self.card {
            Card::Looking(focus) => {
                lines.push(body(&format!("Reading {focus}…"), t.dim));
                "CLAUDE · LOOKING".to_string()
            }
            Card::Error(e) => {
                lines.push(body(e, t.text));
                "CLAUDE".to_string()
            }
            Card::Insight { who, headline, points, actions } => {
                lines.push((headline.clone(), Face::Semi, 12.5, t.text, 0.0, 0.0));
                for p in points {
                    lines.push((format!("•  {p}"), Face::Sans, 12.5, t.text, 6.0, 3.0));
                }
                for a in actions {
                    lines.push((format!("→  {a}"), Face::Sans, 12.5, t.text, 0.0, 4.0));
                }
                who.clone()
            }
            Card::NoCredentials | Card::Default if !credentials => {
                lines.push(body("Add Claude credentials to get insights.", t.dim));
                lines.push(("Paste an API key in Settings".into(), Face::Semi, 12.5, IRIS, 0.0, 2.0));
                if matches!(self.card, Card::NoCredentials) {
                    lines.push(("or run `ant auth login` and restart Sentio.".into(), Face::Sans, 12.5, t.dim, 0.0, 2.0));
                }
                link = true;
                "CLAUDE".to_string()
            }
            Card::NoCredentials | Card::Default => {
                let hint = if hover {
                    "Rest the pointer on CPU, Memory, Disk or GPU for a quick read, or ask below."
                } else {
                    "Ask below for a read on this machine."
                };
                lines.push(body(hint, t.dim));
                "CLAUDE".to_string()
            }
        };
        if link {
            self.add_hit(r, Hit::Settings);
        }
        c.fill(r, 12.0, t.insight);
        c.stroke(r, 12.0, alpha(IRIS, 0.4), 1.0);
        let inside = R::new(r.x + 11.0, r.y + 7.0, r.w - 22.0, r.h - 14.0);
        let heights: Vec<f32> = lines.iter().map(|l| c.measure(&l.0, l.1, l.2, inside.w - l.4, true).1).collect();
        let total: f32 = 18.0 + heights.iter().sum::<f32>() + lines.iter().map(|l| l.5).sum::<f32>();
        self.card_at = r;
        self.card_max = (total - inside.h).max(0.0);
        self.card_scroll = self.card_scroll.min(self.card_max);
        c.clip(Some(inside));
        let mut y = inside.y - self.card_scroll;
        c.line_text(&who, Face::MonoBold, 10.0, IRIS, inside.x, y + 1.0, inside.w);
        y += 18.0;
        for ((s, face, px, color, indent, gap), h) in lines.into_iter().zip(heights) {
            y += gap;
            c.text(&s, face, px, color, R::new(inside.x + indent, y, inside.w - indent, h + 2.0), true, LEFT);
            y += h;
        }
        c.clip(None);
        scrollbar(c, inside, self.card_scroll, self.card_max, t.track);
    }

    // ------------------------------------------------------------ acting

    fn invalidate(&self) {
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    fn ask(&mut self, focus: &str, source: &'static str) {
        self.manual = true;
        self.asked = focus.to_string();
        self.card_scroll = 0.0;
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
        let now = crate::model::now_ms() / 1000;
        let ago = now.saturating_sub(j["at"].as_u64().unwrap_or(now));
        let when = match () {
            _ if j["source"] == "auto" => "NOTICED".to_string(),
            _ if ago < 5 => "JUST NOW".to_string(),
            _ => format!("{ago} S AGO"),
        };
        let i = &j["insight"];
        self.card = Card::Insight {
            who: format!("CLAUDE · {when}"),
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
            Hit::Dashboard | Hit::Finding => open(&format!("http://127.0.0.1:{port}/")),
            Hit::Settings => open(&format!("http://127.0.0.1:{port}/settings")),
            Hit::Row(key) => open(&format!("http://127.0.0.1:{port}/?group={}&mode={}", encode(&key), self.mode.key())),
            Hit::Mode(mode) => {
                self.mode = mode;
                self.list_scroll = 0.0;
                self.refresh();
                return false;
            }
            Hit::Tile(res) | Hit::More(res) => {
                self.tab = Some(res);
                self.list_scroll = 0.0;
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
        if let Some(Hit::Tile(res)) = hit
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
        unsafe { EndPaint(self.hwnd, &ps) };
    }
}

fn scrollbar(c: &Canvas, view: R, at: f32, max: f32, color: u32) {
    if max <= 0.0 {
        return;
    }
    let h = (view.h * view.h / (view.h + max)).max(20.0);
    c.fill(R::new(view.x + view.w - 3.0, view.y + (view.h - h) * at / max, 3.0, h), 1.5, color);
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
        WM_ACTIVATE => {
            // Leaving the popup closes it.
            if (wparam & 0xFFFF) as u32 == WA_INACTIVE {
                later_close();
            }
            0
        }
        WM_CLOSE => {
            close();
            0
        }
        WM_TIMER => {
            with_ui(|u| {
                if wparam == T_HOVER {
                    unsafe { KillTimer(hwnd, T_HOVER) };
                    if let Some(Hit::Tile(res)) = u.hover {
                        u.ask(res, "hover");
                        u.invalidate();
                    }
                    return;
                }
                u.shared.touch();
                let seq = u.shared.current().seq;
                if seq != u.seq {
                    u.seq = seq;
                    u.refresh();
                    u.record();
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

/// GDI+ and the window class are set up on first use.
fn prepare() -> Vec<u16> {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let class = wide("SentioPopup");
    ONCE.call_once(|| unsafe {
        let mut token = 0usize;
        let input = GdiplusStartupInput { GdiplusVersion: 1, DebugEventCallback: 0, SuppressBackgroundThread: 0, SuppressExternalCodecs: 1 };
        GdiplusStartup(&mut token, &input, null_mut());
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
    drop(ui);
    unsafe { DestroyWindow(hwnd) };
    CLOSED.set(Some(Instant::now()));
    crate::win::trim_working_set();
    true
}

/// Opens above the tray icon when `anchor` (its centre, its top) is given, else bottom
/// right; always inside the work area.
pub fn show(shared: &Arc<Shared>, anchor: Option<(f64, f64)>) {
    close();
    let class = prepare();
    let point = anchor.map_or(POINT { x: 0, y: 0 }, |(x, y)| POINT { x: x as i32, y: y as i32 });
    let area = work_area(point);
    let title = wide("Sentio");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            anchor.map_or(area.right - 1, |_| point.x),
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
    let cfg = shared.cfg();
    let past = shared.hist.read().unwrap().since(10);
    let recent = &past[past.len().saturating_sub(60)..];
    let rings = [
        recent.iter().map(|p| p.cpu).collect(),
        recent.iter().map(|p| p.commit).collect(),
        recent.iter().map(|p| p.disk.max((p.lat * 2.0).min(100.0))).collect(),
        recent.iter().map(|p| p.gpu).collect(),
    ];
    let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
    let mut ui = Box::new(Ui {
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
        rings,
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
    });
    ui.refresh();
    ui.follow_auto();

    let margin = (12.0 * scale) as i32;
    let width = (W * scale).round() as i32;
    let height = ((ui.content_height() * scale).round() as i32).min(area.bottom - area.top - 2 * margin);
    ui.size = (width, height);
    let (x, y) = match anchor {
        Some(_) => (
            (point.x - width / 2).clamp(area.left + margin, (area.right - width - margin).max(area.left + margin)),
            if point.y <= area.top { area.top + margin } else { area.bottom - height - margin },
        ),
        None => (area.right - width - margin, area.bottom - height - margin),
    };
    UI.with(|u| *u.borrow_mut() = Some(ui));
    CLOSED.set(None);

    unsafe {
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
        // Windows' own acrylic behind whatever is not painted opaque; no open or close fade.
        set_attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND);
        set_attribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &1i32);
        set_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_TRANSIENTWINDOW);
        DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 });
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);
        SetTimer(hwnd, T_REFRESH, 200, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_is_complete() {
        for name in ["night", "day", "tokyo", "mocha", "dracula", "nord", "github"] {
            let t = theme(name);
            for c in [t.bg, t.text, t.dim, t.accent, t.tile, t.tile_hover, t.track, t.rim, t.rim_top, t.insight, t.glow_a, t.glow_b, t.sheen] {
                assert!(c >> 24 > 0, "{name}");
            }
            assert_eq!(t.dark, name != "day", "{name}");
        }
        assert_eq!(css_color("rgba(20,18,36,.5)"), Some(0x7F14_1224));
    }

    #[test]
    fn keys_survive_the_address() {
        assert_eq!(encode("Claude Code & co"), "Claude%20Code%20%26%20co");
    }
}
