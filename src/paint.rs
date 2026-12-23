//! Drawing shared by the popup and the widget: themes, and a GDI+ canvas with the few
//! shapes they are made of.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

// GDI+ has a constant named `Ok`; this keeps the word meaning success.
#[allow(unused_imports)]
use std::result::Result::Ok;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Graphics::GdiPlus::*;

const THEMES: &str = include_str!("ui/themes.css");
const PARGB32: i32 = 0x000E_200B;

/// GDI+ is set up on first use.
pub fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let mut token = 0usize;
        let input = GdiplusStartupInput { GdiplusVersion: 1, DebugEventCallback: 0, SuppressBackgroundThread: 0, SuppressExternalCodecs: 1 };
        GdiplusStartup(&mut token, &input, null_mut());
    });
}

pub const ICE: u32 = 0xFF6BE4FF;
pub const IRIS: u32 = 0xFF8C7BFF;
pub const ORCHID: u32 = 0xFFE07BFF;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn alpha(color: u32, a: f32) -> u32 {
    (((a.clamp(0.0, 1.0) * 255.0) as u32) << 24) | (color & 0x00FF_FFFF)
}

/// `a` turning into `b` as `k` goes from 0 to 1.
pub fn mix(a: u32, b: u32, k: f32) -> u32 {
    let k = k.clamp(0.0, 1.0);
    [24, 16, 8, 0].iter().fold(0, |out, &s| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        out | (((x + (y - x) * k).round() as u32) << s)
    })
}

/// `color` with only `k` of its opacity left.
pub fn fade(color: u32, k: f32) -> u32 {
    alpha(color, (color >> 24) as f32 / 255.0 * k)
}

// ================================================================== motion

#[derive(Clone, Copy, PartialEq, PartialOrd, Debug, Default)]
pub enum Motion {
    #[default]
    Off,
    /// Only answers to the pointer move.
    Reduced,
    /// Values glide too.
    Full,
}

impl Motion {
    /// The setting, unless Windows' own "Animation effects" switch is off.
    pub fn from(setting: &str) -> Motion {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
        let mut on = 1i32;
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut c_void, 0) };
        match setting {
            _ if on == 0 => Motion::Off,
            "off" => Motion::Off,
            "full" => Motion::Full,
            _ => Motion::Reduced,
        }
    }
}

/// Time between frames, and whether anything still has somewhere to go. Frames are drawn
/// only while it has, so a still picture costs nothing.
pub struct Clock {
    last: Option<std::time::Instant>,
    step: f32,
    pub moving: bool,
}

impl Clock {
    pub fn new() -> Clock {
        Clock { last: None, step: 0.0, moving: false }
    }

    /// Starts a frame.
    pub fn tick(&mut self) {
        let now = std::time::Instant::now();
        // After a rest the first step is one frame long, not the whole rest.
        self.step = self.last.filter(|_| self.moving).map_or(0.016, |l| (now - l).as_secs_f32().min(0.05));
        self.last = Some(now);
        self.moving = false;
    }

    /// Moves `v` towards `to`, covering most of the way in about three times `tau` seconds.
    pub fn ease(&mut self, v: &mut f32, to: f32, tau: f32, near: f32, on: bool) {
        if !on || (to - *v).abs() <= near {
            *v = to;
        } else {
            *v += (to - *v) * (1.0 - (-self.step / tau).exp());
            self.moving = true;
        }
    }
}

// ================================================================== themes

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Typeface {
    #[default]
    Sans,
    Mono,
    Serif,
}

/// How hard something is working, from its resource's own thresholds.
#[derive(Clone, Copy, Default, PartialEq, PartialOrd, Debug)]
pub enum Load {
    #[default]
    Calm,
    Busy,
    Strained,
    Critical,
}

pub fn load(p: f64, busy: f64, strained: f64, critical: f64) -> Load {
    if p >= critical {
        Load::Critical
    } else if p >= strained {
        Load::Strained
    } else if p >= busy {
        Load::Busy
    } else {
        Load::Calm
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Theme {
    pub bg: u32,
    pub text: u32,
    pub dim: u32,
    pub accent: u32,
    pub tile: u32,
    pub tile_hover: u32,
    pub track: u32,
    pub rim: u32,
    pub rim_top: u32,
    pub insight: u32,
    pub glow_a: u32,
    pub glow_b: u32,
    pub sheen: u32,
    pub calm: u32,
    pub busy: u32,
    pub strained: u32,
    pub critical: u32,
    /// How much of `bg` covers the glass.
    pub wash: f32,
    /// Factor for every corner radius.
    pub round: f32,
    /// Width of the outline around panels; 0 for none.
    pub edge: f32,
    pub face: Typeface,
    pub dark: bool,
}

impl Theme {
    pub fn load(&self, l: Load) -> u32 {
        [self.calm, self.busy, self.strained, self.critical][l as usize]
    }

    pub fn state(&self, state: &str) -> u32 {
        match state {
            "calm" => self.calm,
            "busy" => self.busy,
            "strained" => self.strained,
            "critical" => self.critical,
            _ => self.text,
        }
    }

    pub fn level(&self, level: &str) -> u32 {
        match level {
            "crit" => self.critical,
            "warn" => self.strained,
            _ => self.accent,
        }
    }
}

/// `#RRGGBB` or `rgba(r,g,b,a)` as 0xAARRGGBB.
pub fn css_color(v: &str) -> Option<u32> {
    let v = v.trim();
    if let Some(hex) = v.strip_prefix('#') {
        return u32::from_str_radix(hex, 16).ok().map(|c| 0xFF00_0000 | c);
    }
    let mut p = v.strip_prefix("rgba(")?.strip_suffix(')')?.split(',').map(str::trim);
    let mut channel = || p.next()?.parse::<f32>().ok();
    let (r, g, b, a) = (channel()?, channel()?, channel()?, channel()?);
    Some(alpha(((r as u32) << 16) | ((g as u32) << 8) | b as u32, a))
}

/// Every theme's id, in the order Settings shows them.
pub fn theme_ids() -> impl Iterator<Item = &'static str> {
    THEMES.split("html[data-theme=").skip(1).filter_map(|s| s.split_once("]{").map(|x| x.0))
}

/// The same file the dashboard uses, so a theme looks alike in both. Read once per theme.
pub fn theme(name: &str) -> Theme {
    thread_local!(static KNOWN: std::cell::RefCell<HashMap<String, Theme>> = std::cell::RefCell::default());
    KNOWN.with_borrow_mut(|known| match known.get(name) {
        Some(t) => *t,
        None => *known.entry(name.to_string()).or_insert(read_theme(name)),
    })
}

fn read_theme(name: &str) -> Theme {
    let vars = theme_vars(name);
    let n = |k: &str, or: f32| vars.get(k).and_then(|v| v.parse().ok()).unwrap_or(or);
    let c = |k: &str| vars.get(k).and_then(|v| css_color(v)).unwrap_or(0);
    // the shared shade unless the theme has its own
    let state = |k: &str| vars.get(k).copied().or_else(|| root_var(k)).and_then(css_color).unwrap_or(0);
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
        calm: state("--calm"),
        busy: state("--busy"),
        strained: state("--strained"),
        critical: state("--critical"),
        wash: n("--wash", 0.45),
        round: n("--round", 1.0),
        edge: n("--edge", 0.0),
        face: match vars.get("--face") {
            Some(&"mono") => Typeface::Mono,
            Some(&"serif") => Typeface::Serif,
            _ => Typeface::Sans,
        },
        dark: vars.get("color-scheme") != Some(&"light"),
    }
}

pub fn theme_name(id: &str) -> &'static str {
    theme_vars(id).get("--name").map_or("", |n| n.trim_matches('\''))
}

fn theme_vars(id: &str) -> HashMap<&'static str, &'static str> {
    let find = |id: &str| THEMES.split_once(&format!("html[data-theme={id}]{{")).and_then(|(_, rest)| rest.split_once('}'));
    let block = find(id).or_else(|| find("night")).map_or("", |x| x.0);
    block.split(';').filter_map(|d| d.trim().split_once(':')).collect()
}

fn root_var(k: &str) -> Option<&'static str> {
    let (block, _) = THEMES.split_once(":root{")?.1.split_once('}')?;
    block.split(';').filter_map(|d| d.trim().split_once(':')).find(|(name, _)| *name == k).map(|x| x.1)
}

// ================================================================== drawing

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Sans,
    Semi,
    /// Headlines and large numbers.
    Display,
    Mono,
    MonoBold,
    Icons,
}

pub const LEFT: u8 = 0;
pub const CENTER: u8 = 1;
pub const RIGHT: u8 = 2;

#[derive(Clone, Copy, Debug)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// What a part of the picture was drawn from and where, and its pixels.
type Kept = ((u64, Theme, (i32, i32, i32, i32)), Vec<u32>);

/// The off-screen bitmap a frame is drawn into, with the fonts made for it.
pub struct Canvas {
    pub dc: HDC,
    bitmap: HBITMAP,
    image: *mut GpBitmap,
    pub g: *mut GpGraphics,
    pub size: (i32, i32),
    pub bits: *mut u32,
    /// The wash and soft lights for one theme, kept because drawing them costs far more
    /// than everything on top.
    backdrop: Option<(Theme, Vec<u32>)>,
    fonts: HashMap<(Face, u32), (*mut GpFontFamily, *mut GpFont)>,
    widths: HashMap<(&'static str, Face, u32), f32>,
    heights: HashMap<(Face, u32), f32>,
    kept: HashMap<usize, Kept>,
    face: Typeface,
    /// A font of the user's choice for everything but icons; empty for the theme's.
    family: String,
    round: f32,
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Option<Canvas> {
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
            Some(Canvas { dc, bitmap, image, g, size: (w, h), bits: bits as *mut u32, backdrop: None, fonts: HashMap::new(), widths: HashMap::new(), heights: HashMap::new(), kept: HashMap::new(), face: Typeface::Sans, family: String::new(), round: 1.0 })
        }
    }

    /// Takes on a theme's corners and typeface.
    pub fn dress(&mut self, t: &Theme) {
        self.round = t.round;
        if self.face != t.face {
            self.face = t.face;
            self.drop_fonts();
        }
    }

    pub fn use_font(&mut self, family: &str) {
        if self.family != family {
            self.family = family.to_string();
            self.drop_fonts();
        }
    }

    fn drop_fonts(&mut self) {
        self.widths.clear();
        self.heights.clear();
        for (_, (family, font)) in self.fonts.drain() {
            unsafe {
                GdipDeleteFont(font);
                GdipDeleteFontFamily(family);
            }
        }
    }

    /// Finishes drawing, so the pixels can be read.
    pub fn flush(&self) {
        unsafe { GdipFlush(self.g, FlushIntentionSync) };
    }

    /// Starts a frame on nothing: every pixel transparent.
    pub fn clear(&mut self, scale: f32) {
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            GdipResetWorldTransform(self.g);
            GdipGraphicsClear(self.g, 0);
            GdipScaleWorldTransform(self.g, scale, scale, MatrixOrderPrepend);
        }
    }

    /// Starts a frame: the backdrop, copied if it was drawn for this theme before.
    pub fn background(&mut self, t: Theme, scale: f32, draw: impl FnOnce(&Canvas)) {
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
        draw(self);
        unsafe { GdipFlush(self.g, FlushIntentionSync) };
        self.backdrop = Some((t, unsafe { std::slice::from_raw_parts(self.bits, pixels) }.to_vec()));
    }

    /// The pixels a box covers, as (x, y, width, height), as far as they are in the picture.
    /// `up`: how far the content is scrolled.
    pub fn pixels(&self, r: R, scale: f32, up: f32) -> (i32, i32, i32, i32) {
        let at = |v: f32, max: i32| (v as i32).clamp(0, max);
        let (x0, x1) = (at((r.x * scale).floor(), self.size.0), at(((r.x + r.w) * scale).ceil(), self.size.0));
        let (y0, y1) = (at(((r.y - up) * scale).floor(), self.size.1), at(((r.y + r.h - up) * scale).ceil(), self.size.1));
        (x0, y0, x1 - x0, y1 - y0)
    }

    /// Something that looks the same in most frames and has only the backdrop under it: drawn
    /// once, then copied, for as long as `look`, the theme and its place stay the same.
    pub fn keep(&mut self, slot: usize, look: impl std::hash::Hash, t: &Theme, at: (i32, i32, i32, i32), draw: impl FnOnce(&mut Canvas)) {
        use std::hash::{DefaultHasher, Hasher};
        let mut h = DefaultHasher::new();
        look.hash(&mut h);
        let look = (h.finish(), *t, at);
        if let Some((_, pixels)) = self.kept.get(&slot).filter(|k| k.0 == look) {
            self.put_back(at, pixels);
            return;
        }
        draw(self);
        let pixels = self.lift(at);
        self.kept.insert(slot, (look, pixels));
    }

    /// A copy of the pixels at (x, y, width, height), which must lie inside the picture.
    pub fn lift(&self, (x, y, w, h): (i32, i32, i32, i32)) -> Vec<u32> {
        let mut out = Vec::with_capacity((w * h) as usize);
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            for row in y..y + h {
                out.extend_from_slice(std::slice::from_raw_parts(self.bits.add((row * self.size.0 + x) as usize), w as usize));
            }
        }
        out
    }

    /// Puts pixels taken by `lift` back where they were.
    pub fn put_back(&self, (x, y, w, _): (i32, i32, i32, i32), pixels: &[u32]) {
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            for (row, line) in pixels.chunks_exact(w.max(1) as usize).enumerate() {
                std::ptr::copy_nonoverlapping(line.as_ptr(), self.bits.add(((y + row as i32) * self.size.0 + x) as usize), line.len());
            }
        }
    }

    pub fn brush(&self, color: u32, f: impl FnOnce(*mut GpBrush)) {
        let mut b = null_mut();
        unsafe {
            GdipCreateSolidFill(color, &mut b);
            f(b as *mut GpBrush);
            GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    pub fn pen(&self, color: u32, width: f32, f: impl FnOnce(*mut GpPen)) {
        let mut p = null_mut();
        unsafe {
            GdipCreatePen1(color, width, UnitWorld, &mut p);
            GdipSetPenLineCap197819(p, LineCapRound, LineCapRound, 0);
            GdipSetPenLineJoin(p, LineJoinRound);
            f(p);
            GdipDeletePen(p);
        }
    }

    pub fn round_path(&self, r: R, radius: f32, f: impl FnOnce(*mut GpPath)) {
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

    pub fn fill(&self, r: R, radius: f32, color: u32) {
        self.round_path(r, radius * self.round, |p| self.brush(color, |b| unsafe { _ = GdipFillPath(self.g, b, p) }));
    }

    /// A panel, outlined when the theme asks for it.
    pub fn panel(&self, r: R, radius: f32, color: u32, t: &Theme) {
        self.fill(r, radius, color);
        if t.edge > 0.0 {
            let e = t.edge / 2.0;
            self.stroke(R::new(r.x + e, r.y + e, r.w - t.edge, r.h - t.edge), radius, t.rim, t.edge);
        }
    }

    pub fn stroke(&self, r: R, radius: f32, color: u32, width: f32) {
        self.stroke_exactly(r, radius * self.round, color, width);
    }

    /// An outline that must match a shape the theme does not control.
    pub fn stroke_exactly(&self, r: R, radius: f32, color: u32, width: f32) {
        self.round_path(r, radius, |p| self.pen(color, width, |pen| unsafe { _ = GdipDrawPath(self.g, pen, p) }));
    }

    pub fn dot(&self, cx: f32, cy: f32, radius: f32, color: u32) {
        self.brush(color, |b| unsafe { _ = GdipFillEllipse(self.g, b, cx - radius, cy - radius, radius * 2.0, radius * 2.0) });
    }

    /// A soft light: `color` in the middle fading to nothing at `radius`.
    pub fn glow(&self, cx: f32, cy: f32, radius: f32, color: u32) {
        self.glow_on(cx, cy, radius, color, None);
    }

    /// The same light, only on a box with rounded corners.
    pub fn glow_in(&self, r: R, corner: f32, cx: f32, cy: f32, radius: f32, color: u32) {
        self.round_path(r, corner * self.round, |p| self.glow_on(cx, cy, radius, color, Some(p)));
    }

    fn glow_on(&self, cx: f32, cy: f32, radius: f32, color: u32, on: Option<*mut GpPath>) {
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
            GdipFillPath(self.g, brush as *mut GpBrush, on.unwrap_or(path));
            GdipDeleteBrush(brush as *mut GpBrush);
            GdipDeletePath(path);
        }
    }

    pub fn font(&mut self, face: Face, px: f32) -> *mut GpFont {
        let key = (face, (px * 10.0) as u32);
        if let Some(&(_, f)) = self.fonts.get(&key) {
            return f;
        }
        let (names, style): (&[&str], i32) = match (face, self.face) {
            (Face::Icons, _) => (&["Segoe Fluent Icons", "Segoe MDL2 Assets"], 0),
            (Face::Mono, _) | (Face::Sans, Typeface::Mono) => (&["Cascadia Mono", "Consolas"], 0),
            (Face::MonoBold, _) | (Face::Semi, Typeface::Mono) => (&["Cascadia Mono", "Consolas"], FontStyleBold),
            (Face::Display, Typeface::Mono) => (&["Cascadia Mono", "Consolas"], FontStyleBold),
            (Face::Sans, Typeface::Serif) => (&["Cambria", "Georgia"], 0),
            (Face::Semi | Face::Display, Typeface::Serif) => (&["Cambria", "Georgia"], FontStyleBold),
            // Windows 11's own typeface, in the cut made for each size
            (Face::Sans, _) => (&["Segoe UI Variable Text", "Segoe UI"], 0),
            (Face::Semi, _) => (&["Segoe UI Variable Text Semibold", "Segoe UI Semibold", "Segoe UI"], 0),
            (Face::Display, _) => (&["Segoe UI Variable Display Semib", "Segoe UI Semibold", "Segoe UI"], 0),
        };
        // Cascadia is much wider than Segoe: a little smaller, so labels still fit.
        let px = if self.face == Typeface::Mono && matches!(face, Face::Sans | Face::Semi | Face::Display) { px * 0.9 } else { px };
        let own = Some(self.family.as_str()).filter(|f| !f.is_empty() && face != Face::Icons);
        let style = if own.is_some() && matches!(face, Face::Semi | Face::Display | Face::MonoBold) { FontStyleBold } else { style };
        let mut family = null_mut();
        let mut font = null_mut();
        for name in own.iter().chain(names) {
            unsafe {
                family = font_family(name, style == FontStyleBold);
                if family.is_null() {
                    continue;
                }
                // Some fonts exist only in bold, or only without it.
                if [style, 0, FontStyleBold, FontStyleItalic].iter().any(|&s| GdipCreateFont(family, px, s, UnitPixel, &mut font) == 0) {
                    break;
                }
                GdipDeleteFontFamily(family);
                family = null_mut();
            }
        }
        self.fonts.insert(key, (family, font));
        font
    }

    pub fn format(&self, wrap: bool, align: u8, f: impl FnOnce(*const GpStringFormat)) {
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
    pub fn measure(&mut self, s: &str, face: Face, px: f32, max: f32, wrap: bool) -> (f32, f32) {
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

    /// Width of a text that never changes, measured once.
    pub fn width(&mut self, s: &'static str, face: Face, px: f32) -> f32 {
        let key = (s, face, (px * 10.0) as u32);
        if let Some(w) = self.widths.get(&key) {
            return *w;
        }
        let w = if s.is_empty() { 0.0 } else { self.measure(s, face, px, 1000.0, false).0 };
        self.widths.insert(key, w);
        w
    }

    /// Height of one line, whatever is in it.
    pub fn line(&mut self, face: Face, px: f32) -> f32 {
        let key = (face, (px * 10.0) as u32);
        if let Some(h) = self.heights.get(&key) {
            return *h;
        }
        let h = self.measure("0", face, px, 1000.0, false).1;
        self.heights.insert(key, h);
        h
    }

    /// Lays another picture of the same size over this one.
    pub fn over(&self, top: &Canvas) {
        if self.size != top.size {
            return;
        }
        self.flush();
        top.flush();
        let n = (self.size.0 * self.size.1) as usize;
        let (below, above) = unsafe { (std::slice::from_raw_parts_mut(self.bits, n), std::slice::from_raw_parts(top.bits, n)) };
        for (b, &a) in below.iter_mut().zip(above) {
            let clear = 255 - (a >> 24);
            if clear == 0 {
                *b = a;
            } else if clear < 255 {
                // both are premultiplied; two channels at a time
                let part = |v: u32| {
                    let v = (v & 0x00FF_00FF) * clear + 0x0080_0080;
                    ((v + (v >> 8 & 0x00FF_00FF)) >> 8) & 0x00FF_00FF
                };
                *b = a + (part(*b) | part(*b >> 8) << 8);
            }
        }
    }

    /// A line drawing in a `size` square: M and L move and draw, Z closes, R is a rounded
    /// box (x y w h r), O a circle (cx cy r), A part of an ellipse (cx cy rx ry from sweep),
    /// F and D a filled box and dot. Coordinates are on a 16×16 grid.
    pub fn icon(&self, strokes: &str, x: f32, y: f32, size: f32, color: u32) {
        let k = size / 16.0;
        let mut it = strokes.split_ascii_whitespace();
        self.pen(color, (1.25 * k).max(0.9), |pen| unsafe {
            let (mut start, mut at) = ((0.0, 0.0), (0.0, 0.0));
            while let Some(op) = it.next() {
                let mut n = || it.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0) * k;
                match op {
                    "M" => {
                        at = (x + n(), y + n());
                        start = at;
                    }
                    "L" => {
                        let to = (x + n(), y + n());
                        GdipDrawLine(self.g, pen, at.0, at.1, to.0, to.1);
                        at = to;
                    }
                    "Z" => _ = GdipDrawLine(self.g, pen, at.0, at.1, start.0, start.1),
                    "R" => {
                        let (r, radius) = (R::new(x + n(), y + n(), n(), n()), n());
                        self.round_path(r, radius, |p| _ = GdipDrawPath(self.g, pen, p));
                    }
                    "O" => {
                        let (cx, cy, r) = (x + n(), y + n(), n());
                        GdipDrawEllipse(self.g, pen, cx - r, cy - r, 2.0 * r, 2.0 * r);
                    }
                    "A" => {
                        let (cx, cy, rx, ry) = (x + n(), y + n(), n(), n());
                        let (from, sweep) = (n() / k, n() / k);
                        GdipDrawArc(self.g, pen, cx - rx, cy - ry, 2.0 * rx, 2.0 * ry, from, sweep);
                    }
                    "F" => {
                        let r = R::new(x + n(), y + n(), n(), n());
                        self.round_path(r, 0.4 * k, |p| self.brush(color, |b| _ = GdipFillPath(self.g, b, p)));
                    }
                    "D" => {
                        let (cx, cy, r) = (x + n(), y + n(), n());
                        self.dot(cx, cy, r, color);
                    }
                    _ => {}
                }
            }
        });
    }

    /// What has been drawn, as a bitmap file with transparency.
    pub fn bmp(&self) -> Vec<u8> {
        self.flush();
        let (w, h) = self.size;
        let pixels = unsafe { std::slice::from_raw_parts(self.bits, (w * h) as usize) };
        // BITMAPV4HEADER: 32-bit rows, top-down, with an alpha mask.
        let mut out = Vec::with_capacity(122 + pixels.len() * 4);
        out.extend(b"BM");
        for v in [122 + pixels.len() as u32 * 4, 0, 122, 108, w as u32, (-h) as u32, 1 | (32 << 16), 3, 0, 2835, 2835, 0, 0] {
            out.extend(v.to_le_bytes());
        }
        for v in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000, 0x7352_4742] {
            out.extend(v.to_le_bytes());
        }
        out.resize(122, 0);
        for p in pixels {
            // premultiplied to straight alpha
            let a = p >> 24;
            let ch = |s: u32| (((p >> s) & 255) * 255).checked_div(a).unwrap_or(0).min(255) << s;
            out.extend((a << 24 | ch(16) | ch(8) | ch(0)).to_le_bytes());
        }
        out
    }

    /// Text that ends in "…" when it does not fit `r`.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, s: &str, face: Face, px: f32, color: u32, r: R, wrap: bool, align: u8) {
        let font = self.font(face, px);
        let text = wide(s);
        let layout = RectF { X: r.x, Y: r.y, Width: r.w, Height: r.h };
        let g = self.g;
        self.format(wrap, align, |f| {
            self.brush(color, |b| unsafe { _ = GdipDrawString(g, text.as_ptr(), -1, font, &layout, f, b) });
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn line_text(&mut self, s: &str, face: Face, px: f32, color: u32, x: f32, y: f32, w: f32) {
        self.text(s, face, px, color, R::new(x, y, w, px * 1.6), false, LEFT);
    }

    pub fn clip(&self, r: Option<R>) {
        unsafe {
            match r {
                Some(r) => _ = GdipSetClipRect(self.g, r.x, r.y, r.w, r.h, CombineModeReplace),
                None => _ = GdipResetClip(self.g),
            }
        }
    }

    /// The logo: two arcs forming an S around a core in the state's colour.
    pub fn mark(&self, x: f32, y: f32, size: f32, core: u32) {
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
    pub fn spark(&self, values: &VecDeque<f32>, r: R, color: u32) {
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

    /// Part of a circle, clockwise from the top.
    pub fn arc(&self, cx: f32, cy: f32, radius: f32, width: f32, share: f32, color: u32) {
        self.pen(color, width, |pen| unsafe {
            _ = GdipDrawArc(self.g, pen, cx - radius, cy - radius, radius * 2.0, radius * 2.0, -90.0, 360.0 * share.clamp(0.0, 1.0));
        });
    }

    /// The four-pointed star on the Ask button.
    pub fn star(&self, cx: f32, cy: f32, radius: f32, color: u32) {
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

/// The installed font files by the full name of the font in them, lower case.
fn font_files() -> HashMap<String, String> {
    use windows_sys::Win32::System::Registry::*;
    let mut files = HashMap::new();
    let folder = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()) + "\\Fonts\\";
    // the machine's, then the user's own
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        unsafe {
            let mut key = null_mut();
            if RegOpenKeyExW(root, wide("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts").as_ptr(), 0, KEY_READ, &mut key) != 0 {
                continue;
            }
            for i in 0.. {
                let (mut name, mut data) = ([0u16; 512], [0u16; 1024]);
                let (mut n, mut size, mut kind) = (name.len() as u32, size_of_val(&data) as u32, 0);
                match RegEnumValueW(key, i, name.as_mut_ptr(), &mut n, null_mut(), &mut kind, data.as_mut_ptr() as *mut u8, &mut size) {
                    0 if kind == REG_SZ => {}
                    0 | 234 => continue, // something else, or too long to be a font
                    _ => break,
                }
                let end = data.iter().position(|&c| c == 0).unwrap_or(data.len());
                let file = String::from_utf16_lossy(&data[..end]);
                let file = if file.contains('\\') { file } else { folder.clone() + &file };
                // "Cambria & Cambria Math (TrueType)"
                let name = String::from_utf16_lossy(&name[..n as usize]).to_lowercase();
                for one in name.split(" (").next().unwrap_or("").split(" & ") {
                    files.insert(one.trim_end_matches(" regular").to_string(), file.clone());
                }
            }
            RegCloseKey(key);
        }
    }
    files
}

/// A font by name, or null. Asking GDI+ for an installed one makes it open every font there
/// is, which can take many seconds on a busy machine, so it gets just the file instead; it
/// looks for itself only when that does not work out.
fn font_family(name: &str, bold: bool) -> *mut GpFontFamily {
    use std::sync::Mutex;
    /// Collections with one file each (as addresses; they are kept for good), 0 for none.
    static OPENED: Mutex<Option<HashMap<(String, bool), usize>>> = Mutex::new(None);
    static FILES: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
    let mut opened = OPENED.lock().unwrap();
    let collection = *opened.get_or_insert_default().entry((name.to_string(), bold)).or_insert_with(|| {
        let files = FILES.get_or_init(font_files);
        let name = name.to_lowercase();
        // One file has every cut of Windows 11's own typeface.
        let name = if name.starts_with("segoe ui variable") { "segoe ui variable" } else { &name };
        let real = if bold { files.get(&format!("{name} bold")) } else { None };
        let Some(file) = real.or_else(|| files.get(name)) else { return 0 };
        let mut c = null_mut();
        unsafe { (GdipNewPrivateFontCollection(&mut c) == 0 && GdipPrivateAddFontFile(c, wide(file).as_ptr()) == 0) as usize * c as usize }
    });
    let mut family = null_mut();
    unsafe {
        if collection == 0 || GdipCreateFontFamilyFromName(wide(name).as_ptr(), collection as *mut GpFontCollection, &mut family) != 0 {
            family = null_mut();
            if GdipCreateFontFamilyFromName(wide(name).as_ptr(), null_mut(), &mut family) != 0 {
                return null_mut();
            }
        }
    }
    family
}

/// The names of every font installed, for Settings.
pub fn installed_fonts() -> Vec<String> {
    start();
    let mut names = Vec::new();
    unsafe {
        let (mut all, mut n) = (null_mut(), 0);
        if GdipNewInstalledFontCollection(&mut all) != 0 {
            return names;
        }
        GdipGetFontCollectionFamilyCount(all, &mut n);
        let mut families: Vec<*mut GpFontFamily> = vec![null_mut(); n.max(0) as usize];
        GdipGetFontCollectionFamilyList(all, n, families.as_mut_ptr(), &mut n);
        for f in families.into_iter().take(n.max(0) as usize) {
            let mut name = [0u16; 33]; // LF_FACESIZE and room to spare
            if GdipGetFamilyName(f, name.as_mut_ptr(), 0) == 0 {
                let end = name.iter().position(|&c| c == 0).unwrap_or(32);
                names.push(String::from_utf16_lossy(&name[..end]));
            }
        }
    }
    names.retain(|n| !n.is_empty() && !n.starts_with('@'));
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

impl Drop for Canvas {
    fn drop(&mut self) {
        self.drop_fonts();
        unsafe {
            GdipDeleteGraphics(self.g);
            GdipDisposeImage(self.image as *mut GpImage);
            DeleteDC(self.dc);
            DeleteObject(self.bitmap as _);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: u32, b: u32) -> f32 {
        let lum = |c: u32| {
            let ch = |s: u32| {
                let v = ((c >> s) & 255) as f32 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
        };
        let (a, b) = (lum(a) + 0.05, lum(b) + 0.05);
        a.max(b) / a.min(b)
    }

    #[test]
    fn a_font_that_is_gone_still_draws() {
        start();
        let mut c = Canvas::new(1, 1).unwrap();
        for family in ["", "No Such Font", "Consolas"] {
            c.use_font(family);
            for face in [Face::Sans, Face::Semi, Face::Display, Face::Mono, Face::MonoBold, Face::Icons] {
                assert!(!c.font(face, 12.0).is_null(), "{family}");
            }
        }
        assert!(installed_fonts().iter().any(|n| n == "Segoe UI"));
    }

    #[test]
    fn fonts_from_their_files_look_the_same() {
        start();
        let files = font_files();
        for (name, bold) in [("Segoe UI", false), ("Segoe UI", true), ("Segoe UI Semibold", false), ("Consolas", false), ("Consolas", true), ("Cambria", true)] {
            assert!(files.contains_key(&(name.to_lowercase() + if bold { " bold" } else { "" })), "{name}");
            let draw = |family: *mut GpFontFamily| unsafe {
                let c = Canvas::new(200, 40).unwrap();
                let (mut font, mut brush) = (null_mut(), null_mut());
                assert_eq!(GdipCreateFont(family, 20.0, if bold { FontStyleBold } else { 0 }, UnitPixel, &mut font), 0, "{name}");
                GdipCreateSolidFill(0xFFFFFFFF, &mut brush);
                let room = RectF { X: 0.0, Y: 0.0, Width: 200.0, Height: 40.0 };
                GdipDrawString(c.g, wide("CPU 42.7%").as_ptr(), -1, font, &room, null_mut(), brush as *mut GpBrush);
                GdipFlush(c.g, FlushIntentionSync);
                std::slice::from_raw_parts(c.bits, 200 * 40).to_vec()
            };
            let mut system = null_mut();
            assert_eq!(unsafe { GdipCreateFontFamilyFromName(wide(name).as_ptr(), null_mut(), &mut system) }, 0);
            let ours = draw(font_family(name, bold));
            assert!(ours.iter().any(|&p| p != 0) && ours == draw(system), "{name} bold {bold}");
        }
    }

    #[test]
    fn colours_mix() {
        assert_eq!(mix(0x0000_0000, 0xFF80_4020, 1.0), 0xFF80_4020);
        assert_eq!(mix(0xFF00_0000, 0xFFFF_FFFF, 0.5), 0xFF80_8080);
        assert_eq!(fade(0xFF12_3456, 0.0), 0x0012_3456);
    }

    #[test]
    fn easing_arrives() {
        let (mut c, mut v) = (Clock::new(), 0.0);
        for _ in 0..200 {
            c.moving = true;
            c.step = 0.016;
            c.moving = false;
            c.ease(&mut v, 10.0, 0.06, 0.1, true);
        }
        assert!(v == 10.0 && !c.moving);
        c.ease(&mut v, 3.0, 0.06, 0.1, false);
        assert_eq!(v, 3.0);
    }

    #[test]
    fn every_theme_is_complete() {
        assert_eq!(theme_ids().count(), 15);
        for id in theme_ids() {
            let t = theme(id);
            for c in [t.bg, t.text, t.dim, t.accent, t.tile, t.tile_hover, t.track, t.rim, t.rim_top, t.insight, t.glow_a, t.glow_b, t.sheen, t.calm, t.critical] {
                assert!(c >> 24 > 0, "{id}");
            }
            assert_eq!(t.dark, !["day", "paper", "sakura"].contains(&id), "{id}");
            assert!(!theme_name(id).is_empty(), "{id}");
            // text must stay readable on the theme's own background
            for (what, c) in [("text", t.text), ("dim", t.dim), ("calm", t.calm), ("critical", t.critical)] {
                assert!(contrast(c, t.bg) >= 3.0, "{id} {what} {:.1}", contrast(c, t.bg));
            }
        }
        assert_eq!(css_color("rgba(20,18,36,.5)"), Some(0x7F14_1224));
    }
}
