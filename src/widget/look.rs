//! What the widget says and how each design draws it. Nothing here knows about windows:
//! the same code draws the widget itself and the pictures in Settings.

use std::collections::VecDeque;

use crate::config::WidgetConfig;
use crate::engine::Shared;
use crate::paint::*;
use crate::stats::{self, Stat, Value};
use crate::store::SysPoint;

/// (id, name) of every design, for Settings and the menu.
pub const DESIGNS: &[(&str, &str)] = &[
    ("strip", "Strip"),
    ("double", "Two rows"),
    ("rings", "Rings"),
    ("trace", "Trace"),
    ("bars", "Bars"),
    ("headline", "Headline"),
    ("mark", "Mark"),
    ("card", "Card"),
];

/// The height, in logical pixels, a design of one line is drawn for; `size` scales from it.
pub const BASE: f32 = 28.0;
/// Below this share of its normal size text can't be read: rather show fewer numbers.
const LEAST: f32 = 0.62;

// ================================================================== what it says

#[derive(Clone, PartialEq)]
pub struct Cell {
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    value: Value,
    /// Where its gauge belongs, 0..100.
    gauge: Option<f32>,
    /// None when no history is kept for it.
    past: Option<VecDeque<f32>>,
    widest: (&'static str, &'static str),
}

impl Cell {
    fn new(stat: &'static Stat, value: Value, points: &[SysPoint], decimals: u8) -> Cell {
        let kept = stats::past(stat.id, &SysPoint::default()).is_some();
        Cell {
            id: stat.id,
            label: stat.label,
            icon: stat.icon,
            gauge: value.level.map(|l| l.clamp(0.0, 100.0).round()),
            value,
            past: kept.then(|| points.iter().filter_map(|p| stats::past(stat.id, p)).collect()),
            widest: stats::widest(stat.id, decimals),
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Reading {
    pub state: &'static str,
    title: String,
    detail: String,
    pub cells: Vec<Cell>,
    /// How many of the chosen stats there was no room for.
    more: usize,
}

pub fn read(shared: &Shared, cfg: &WidgetConfig, decimals: u8, history: bool) -> Reading {
    let snap = shared.current();
    let points = if history { shared.hist.read().unwrap().newest(40) } else { Vec::new() };
    let top = snap.apps.iter().max_by(|a, b| a.cpu.total_cmp(&b.cpu)).map(|g| g.label.as_str());
    let cells = cfg
        .metrics
        .iter()
        .filter_map(|id| stats::find(id))
        .map(|stat| Cell::new(stat, stats::value(stat.id, &snap.system, top, decimals), &points, decimals))
        .collect();
    let state = snap.headline.state;
    let title = state[..1].to_uppercase() + &state[1..];
    let detail = snap.headline.text.strip_prefix("Calm · ").unwrap_or(&snap.headline.text).to_string();
    Reading { state, title, detail, cells, more: 0 }
}

// ================================================================== how it looks

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Design {
    Strip,
    Double,
    Rings,
    Trace,
    Bars,
    Headline,
    Mark,
    Card,
}

impl Design {
    /// Draws the last few minutes.
    pub fn has_history(self) -> bool {
        matches!(self, Design::Trace | Design::Card)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Background {
    Glass,
    Solid,
    None,
}

#[derive(Clone, PartialEq)]
pub struct Spec {
    pub design: Design,
    pub vertical: bool,
    /// Rows of a horizontal design, columns of a vertical one. `fit` sets it.
    lines: usize,
    /// What names each number.
    icons: bool,
    labels: bool,
    /// Room along the long side, 1 = the design's own.
    stretch: f32,
    /// Numbers and gauges by load (true), or all in one colour.
    by_load: bool,
    one: u32,
    background: Background,
    /// How much of the theme's own colour covers what is behind.
    tint: f32,
    /// Chosen font, empty for the theme's, and its size against the design's own.
    font: String,
    text: f32,
    weight: Option<Face>,
    theme: Theme,
}

impl Spec {
    pub fn new(cfg: &WidgetConfig, app_theme: &str, light_behind: bool) -> Spec {
        let design = match cfg.design.as_str() {
            "double" => Design::Double,
            "rings" => Design::Rings,
            "trace" => Design::Trace,
            "bars" => Design::Bars,
            "headline" => Design::Headline,
            "mark" => Design::Mark,
            "card" => Design::Card,
            _ => Design::Strip,
        };
        let background = match cfg.background.as_str() {
            "solid" => Background::Solid,
            "none" => Background::None,
            _ => Background::Glass,
        };
        let mut t = theme(if cfg.theme == "app" { app_theme } else { &cfg.theme });
        if background == Background::None {
            // Nothing behind it but Windows: take the text colours that suit the taskbar.
            let on = theme(if light_behind { "day" } else { "night" });
            (t.text, t.dim, t.track, t.dark) = (on.text, on.dim, alpha(on.text, 0.22), on.dark);
            (t.calm, t.busy, t.strained, t.critical) = (on.calm, on.busy, on.strained, on.critical);
        }
        Spec {
            design,
            vertical: cfg.layout == "vertical" && design != Design::Mark,
            lines: 1,
            icons: matches!(cfg.labels.as_str(), "icons" | "both"),
            labels: matches!(cfg.labels.as_str(), "labels" | "both"),
            stretch: cfg.stretch as f32,
            by_load: cfg.colour == "load",
            one: if cfg.colour == "text" { t.text } else { t.accent },
            background,
            tint: if background == Background::Solid { 1.0 } else { cfg.tint as f32 / 100.0 },
            font: cfg.font.clone(),
            text: cfg.text_size as f32 / 100.0,
            weight: match cfg.weight.as_str() {
                "light" => Some(Face::Sans),
                "bold" => Some(Face::Semi),
                _ => None,
            },
            theme: t,
        }
    }

    /// Takes the taskbar's direction, and a design that fits on it.
    pub fn dock(&mut self, upright: bool) {
        self.vertical = upright && self.design != Design::Mark;
        if self.design == Design::Card {
            self.design = Design::Strip;
        }
        if self.vertical && self.design == Design::Headline {
            (self.design, self.vertical) = (Design::Mark, false);
        }
    }

    fn gauge(&self, l: Load) -> u32 {
        if self.by_load { self.theme.load(l) } else { self.one }
    }

    /// Numbers stay in the text colour until there is something to notice.
    fn number(&self, l: Load) -> u32 {
        if self.by_load && l > Load::Calm { self.theme.load(l) } else { self.theme.text }
    }

    fn radius(&self) -> f32 {
        match (self.design, self.vertical) {
            (Design::Mark, _) => BASE / 2.0,
            (Design::Strip | Design::Rings | Design::Headline, false) if self.lines == 1 => BASE / 2.0,
            (Design::Trace | Design::Bars, false) if self.lines == 1 => 8.0,
            _ => 12.0,
        }
    }

    /// Lines to start from: more only when the screen or taskbar is too short.
    fn first_lines(&self, cells: usize) -> usize {
        match (self.design, self.vertical) {
            (Design::Double, _) => 2,
            (Design::Card, false) => cells.div_ceil(6),
            (Design::Card, true) => cells.div_ceil(12),
            _ => 1,
        }
        .clamp(1, cells.max(1))
    }
}

/// Widths of one cell's parts.
#[derive(Clone, Copy, Default)]
struct Parts {
    gauge: f32,
    name: f32,
    number: f32,
    unit: f32,
}

/// The filled part of a gauge. It is all that moves between two readings, so it is drawn by
/// itself, on top of a picture of everything else.
pub struct Dial {
    pub id: &'static str,
    /// Where it belongs, 0..100.
    pub level: f32,
    color: u32,
    shape: Shape,
    /// Where it is in the picture, what is under it, and how far it was last drawn.
    at: (i32, i32, i32, i32),
    under: Vec<u32>,
    shown: f32,
}

impl Dial {
    fn new(id: &'static str, level: f32, color: u32, shape: Shape) -> Dial {
        Dial { id, level, color, shape, at: (0, 0, 0, 0), under: Vec::new(), shown: 0.0 }
    }

    /// The box it stays in, and how far its end travels from 0 to 100.
    fn reach(&self) -> (R, f32) {
        match self.shape {
            Shape::Ring(cx, cy) => (R::new(cx - 12.0, cy - 12.0, 24.0, 24.0), 66.6),
            Shape::Bar(r, _) => (r, r.w.max(r.h)),
        }
    }

    fn draw(&mut self, c: &Canvas, level: f32) {
        self.shown = level;
        let share = level / 100.0;
        match self.shape {
            Shape::Ring(cx, cy) => c.arc(cx, cy, 10.6, 2.4, share.max(0.02), self.color),
            Shape::Bar(r, upright) => {
                let share = share.max(0.08);
                let filled = if upright { R::new(r.x, r.y + r.h * (1.0 - share), r.w, r.h * share) } else { R::new(r.x, r.y, r.w * share, r.h) };
                c.fill(filled, r.w.min(r.h) / 2.0, self.color);
            }
        }
    }
}

enum Shape {
    /// Around this point.
    Ring(f32, f32),
    /// Along this track, from the bottom if upright.
    Bar(R, bool),
}

/// Lays a design out from its top-left corner. The same code measures (`on` = false) and
/// draws, so the window always fits what is in it.
struct Pen<'a> {
    c: &'a mut Canvas,
    s: &'a Spec,
    on: bool,
    dials: Vec<Dial>,
}

const NUMBER: f32 = 12.5;
const LABEL: f32 = 10.0;
/// A unit's size against its number's.
const UNIT: f32 = 0.72;
const ICON: f32 = 13.0;
const RING: f32 = 24.0;

impl Pen<'_> {
    /// Width of a text that never changes.
    fn width(&mut self, s: &'static str, face: Face, px: f32) -> f32 {
        self.c.width(s, self.s.weight.unwrap_or(face), px * self.s.text)
    }

    fn shade(&self) -> Option<u32> {
        (self.s.background == Background::None).then_some(if self.s.theme.dark { 0x7000_0000 } else { 0x70FF_FFFF })
    }

    /// One line, vertically centred on `cy`.
    #[allow(clippy::too_many_arguments)]
    fn put(&mut self, s: &str, face: Face, px: f32, color: u32, x: f32, w: f32, cy: f32, align: u8) {
        if !self.on || s.is_empty() {
            return;
        }
        let (face, px) = (self.s.weight.unwrap_or(face), px * self.s.text);
        let h = self.c.line(face, px);
        // Digits and capitals sit a little below the middle of their line.
        let r = R::new(x, cy - h / 2.0 - px * 0.06, w, h + 2.0);
        if let Some(shade) = self.shade() {
            self.c.text(s, face, px, shade, R::new(r.x + 0.5, r.y + 0.8, r.w, r.h), false, align);
        }
        self.c.text(s, face, px, color, r, false, align);
    }

    fn icon(&mut self, strokes: &str, x: f32, cy: f32, size: f32, color: u32) {
        if !self.on {
            return;
        }
        if let Some(shade) = self.shade() {
            self.c.icon(strokes, x + 0.5, cy - size / 2.0 + 0.8, size, shade);
        }
        self.c.icon(strokes, x, cy - size / 2.0, size, color);
    }

    fn label_width(&mut self, cell: &Cell, px: f32) -> f32 {
        if self.s.labels { self.width(cell.label, Face::Sans, px) + 1.0 } else { 0.0 }
    }

    fn name_width(&mut self, cell: &Cell, px: f32) -> f32 {
        let label = self.label_width(cell, px);
        match (self.s.icons, self.s.labels) {
            (true, true) => ICON + 4.0 + label,
            (true, false) => ICON,
            _ => label,
        }
    }

    /// The icon, the label or both, in the space `name_width` asks for.
    fn name(&mut self, cell: &Cell, px: f32, x: f32, cy: f32, w: f32) {
        let mut at = x;
        if self.s.icons {
            self.icon(cell.icon, at, cy, ICON, self.s.theme.dim);
            at += ICON + 4.0;
        }
        if self.s.labels {
            self.put(cell.label, Face::Sans, px, self.s.theme.dim, at, x + w - at + 1.0, cy, LEFT);
        }
    }

    /// (number, unit) widths, always for the widest it can get.
    fn number_width(&mut self, cell: &Cell, px: f32) -> (f32, f32) {
        let unit = if cell.widest.1.is_empty() { 0.0 } else { self.width(cell.widest.1, Face::Sans, px * UNIT) + 2.5 };
        (self.width(cell.widest.0, Face::Semi, px) + 1.0, unit)
    }

    /// The number against its unit, so neither moves as it changes.
    fn number(&mut self, cell: &Cell, px: f32, x: f32, w: f32, unit: f32, cy: f32) {
        self.put(&cell.value.number, Face::Semi, px, self.s.number(cell.value.load), x, w, cy, RIGHT);
        // on the number's baseline
        self.put(cell.value.unit, Face::Sans, px * UNIT, self.s.theme.dim, x + w + 1.5, unit + 2.0, cy + px * (1.0 - UNIT) * 0.3 * self.s.text, LEFT);
    }

    fn dot(&mut self, cx: f32, cy: f32, d: &Reading) {
        if self.on {
            self.c.dot(cx, cy, 3.6, self.s.theme.state(d.state));
        }
    }

    fn meter(&mut self, r: R, cell: &Cell, upright: bool) {
        let Some(level) = cell.gauge.filter(|_| self.on) else { return };
        self.c.fill(r, r.w.min(r.h) / 2.0, self.s.theme.track);
        self.dials.push(Dial::new(cell.id, level, self.s.gauge(cell.value.load), Shape::Bar(r, upright)));
    }

    fn spark(&mut self, r: R, cell: &Cell) {
        if let Some(past) = cell.past.as_ref().filter(|_| self.on) {
            self.c.spark(past, r, self.s.gauge(cell.value.load));
        }
    }

    /// A gauge with the stat's icon in it or, without icons, its number.
    fn ring(&mut self, x: f32, cy: f32, cell: &Cell) {
        let cx = x + RING / 2.0;
        if self.on {
            self.c.arc(cx, cy, 10.6, 2.4, 1.0, self.s.theme.track);
            self.dials.push(Dial::new(cell.id, cell.gauge.unwrap_or(0.0), self.s.gauge(cell.value.load), Shape::Ring(cx, cy)));
        }
        if self.s.icons {
            self.icon(cell.icon, cx - 5.5, cy, 11.0, self.s.theme.text);
        } else {
            let px = [10.5, 10.5, 10.5, 9.0, 8.4, 7.2][cell.value.number.chars().count().min(5)] / self.s.text.max(1.0);
            self.put(&cell.value.number, Face::Semi, px, self.s.theme.text, x - 6.0, RING + 12.0, cy, CENTER);
        }
    }

    /// The cells of every design that is a row or column of them: a name, perhaps a gauge,
    /// and a number with its unit. Returns the far corner.
    fn flow(&mut self, d: &Reading, x0: f32, y0: f32) -> (f32, f32) {
        let (design, vertical, k) = (self.s.design, self.s.vertical, self.s.stretch);
        let rings = design == Design::Rings;
        let (lines, n) = (self.s.lines.max(1), d.cells.len());
        // Down each column first, so that pairs belong together and columns line up.
        let per = if vertical { n.div_ceil(lines) } else { lines }.max(1);
        let columns = n.div_ceil(per);
        let tight = !vertical && lines > 1;
        let (gauge_w, step) = match (design, vertical) {
            (Design::Rings, _) => (RING, 26.0 + if vertical { (3.0 * k).min(9.0) } else { 0.0 }),
            (Design::Trace, true) => ((52.0 * k).max(20.0), 23.0),
            (Design::Trace, false) => ((46.0 * k).max(18.0), 19.0),
            (Design::Bars, true) => ((40.0 * k).max(16.0), 17.0),
            (Design::Bars, false) => (5.0, 18.0),
            (_, true) => (0.0, (18.0 * k).max(15.0)),
            _ => (0.0, 17.0),
        };
        // text that is set larger needs taller lines
        let step = step * if rings { 1.0 } else { self.s.text.max(1.0) };
        let gap = if rings { (9.0 * k).max(5.0) } else { (12.0 * k).max(7.0) } + if vertical { 6.0 } else { 0.0 };
        let after = |w: f32| if w > 0.0 { w + 5.0 } else { 0.0 };

        let (mut x, mut bottom) = (x0, y0);
        for column in 0..columns {
            let cells = &d.cells[column * per..n.min((column + 1) * per)];
            let mut parts = Vec::with_capacity(cells.len());
            for cell in cells {
                let has = match design {
                    Design::Rings | Design::Bars => cell.gauge.is_some(),
                    Design::Trace => cell.past.is_some(),
                    _ => false,
                };
                let (number, unit) = self.number_width(cell, NUMBER);
                parts.push(if rings && has {
                    // the icon is in the ring, or else the number is
                    Parts { gauge: gauge_w, name: self.label_width(cell, LABEL), number: if self.s.icons { number } else { 0.0 }, unit }
                } else {
                    Parts { gauge: if has { gauge_w } else { 0.0 }, name: self.name_width(cell, LABEL), number, unit }
                });
            }
            // Among rings, a bare icon lines up with the ones inside them.
            let inset = if rings && self.s.icons && parts.iter().any(|p| p.gauge > 0.0) { (RING - ICON) / 2.0 } else { 0.0 };
            for p in parts.iter_mut().filter(|p| p.gauge == 0.0) {
                p.name += inset;
            }
            let most = |f: fn(&Parts) -> f32| parts.iter().map(f).fold(0.0, f32::max);
            let (name, gauge, unit) = (most(|p| p.name), most(|p| p.gauge), most(|p| p.unit));
            // Names and times start right after their icon and may run under the units; so one
            // long name doesn't push the numbers above it away from their icons.
            let long = |cell: &Cell| cell.widest.0.len() > 6;
            let words = cells.iter().zip(&parts).filter(|(cell, _)| long(cell)).map(|(_, p)| p.number).fold(0.0, f32::max);
            // A number without a gauge may use the gauge's room.
            let number = cells.iter().zip(&parts).filter(|(cell, _)| !long(cell)).map(|(_, p)| p).map(|p| if p.gauge > 0.0 { p.number } else { p.number - after(gauge) }).fold(0.0, f32::max);
            for (i, (cell, p)) in cells.iter().zip(&parts).enumerate() {
                let cy = if vertical || tight { y0 + step * (i as f32 + 0.5) } else { BASE / 2.0 };
                bottom = f32::max(bottom, cy + step / 2.0);
                let has = p.gauge > 0.0;
                if rings && has {
                    self.ring(x, cy, cell);
                    let at = x + after(gauge);
                    if self.s.labels {
                        self.put(cell.label, Face::Sans, LABEL, self.s.theme.dim, at, p.name + 1.0, cy, LEFT);
                    }
                    if self.s.icons {
                        self.number(cell, NUMBER, at + after(name), number, unit, cy);
                    } else {
                        // the unit follows whatever is beside the ring
                        let at = at + if self.s.labels { p.name + 2.0 } else { 0.0 };
                        self.put(cell.value.unit, Face::Sans, NUMBER * UNIT, self.s.theme.dim, at, unit + 6.0, cy, LEFT);
                    }
                    continue;
                }
                self.name(cell, LABEL, x + inset, cy, p.name - inset);
                let at = x + after(name);
                if long(cell) {
                    self.put(&cell.value.number, Face::Semi, NUMBER, self.s.number(cell.value.load), at, words + 1.0, cy, LEFT);
                    continue;
                }
                if !has {
                    self.number(cell, NUMBER, at, after(gauge) + number, unit, cy);
                    continue;
                }
                match (design, vertical) {
                    (Design::Bars, true) => self.meter(R::new(at, cy - 3.0, gauge, 6.0), cell, false),
                    (Design::Bars, false) => {
                        let h = if tight { 13.0 } else { 18.0 };
                        self.meter(R::new(at, cy - h / 2.0, gauge, h), cell, true);
                    }
                    _ => {
                        let h = if tight { 15.0 } else { 18.0 };
                        self.spark(R::new(at, cy - h / 2.0, gauge, h), cell);
                    }
                }
                self.number(cell, NUMBER, at + after(gauge), number, unit, cy);
            }
            x += after(name) + (after(gauge) + number + unit).max(words) + gap;
        }
        if d.more > 0 {
            let w = self.width("+88", Face::Semi, LABEL);
            let (at, cy) = match (vertical, tight) {
                (true, _) => (x0, bottom + step / 2.0),
                (_, true) => (x, (y0 + bottom) / 2.0),
                _ => (x, BASE / 2.0),
            };
            self.put(&format!("+{}", d.more), Face::Semi, LABEL, self.s.theme.dim, at, w + 2.0, cy, LEFT);
            if vertical {
                bottom += step;
            } else {
                x += w + gap;
            }
        }
        (x - gap, bottom)
    }

    fn lay(&mut self, d: &Reading) -> (f32, f32) {
        let t = self.s.theme;
        let k = self.s.stretch;
        let lines = self.s.lines.max(1);
        match (self.s.design, self.s.vertical) {
            (Design::Headline, false) => {
                let w = (236.0 * k).max(110.0);
                self.dot(15.0, 14.0, d);
                let tw = self.c.measure(&d.title, self.s.weight.unwrap_or(Face::Semi), NUMBER * self.s.text, 1000.0, false).0;
                self.put(&d.title, Face::Semi, NUMBER, t.text, 26.0, tw + 3.0, 14.0, LEFT);
                let x = 26.0 + tw + 8.0;
                self.put(&d.detail, Face::Sans, 11.5, t.dim, x, w - x - 11.0, 14.0, LEFT);
                (w, BASE)
            }
            (Design::Headline, true) => {
                let w = (160.0 * k).max(100.0);
                self.dot(15.0, 16.0, d);
                self.put(&d.title, Face::Semi, NUMBER, t.text, 26.0, w - 36.0, 16.0, LEFT);
                if self.on {
                    let face = self.s.weight.unwrap_or(Face::Sans);
                    self.c.text(&d.detail, face, 11.5 * self.s.text, t.dim, R::new(12.0, 27.0, w - 22.0, 40.0), true, LEFT);
                }
                (w, 68.0)
            }
            (Design::Mark, _) => {
                if self.on {
                    self.c.mark(1.5, 1.5, 25.0, t.state(d.state));
                }
                (BASE, BASE)
            }
            (Design::Card, true) => {
                let (mut name, mut number, mut unit, mut alone) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
                for cell in &d.cells {
                    name = name.max(self.name_width(cell, 10.5));
                    let (n, u) = self.number_width(cell, 12.0);
                    unit = unit.max(u);
                    if cell.gauge.is_some() {
                        number = number.max(n);
                    } else {
                        alone = alone.max(n);
                    }
                }
                let lead = if name > 0.0 { name + 8.0 } else { 0.0 };
                let column = (174.0 * k).max(104.0).max(lead + number + unit + 38.0).max(lead + alone + unit);
                let per = d.cells.len().div_ceil(lines).max(1);
                if self.on {
                    self.c.mark(9.0, 8.0, 26.0, t.state(d.state));
                }
                let w = 26.0 + column * lines as f32 + 18.0 * (lines - 1) as f32;
                self.put(&d.title, Face::Semi, 13.0, t.text, 41.0, w - 52.0, 21.0, LEFT);
                let step = 20.0 * self.s.text.max(1.0);
                for (i, cell) in d.cells.iter().enumerate() {
                    let (x, cy) = (13.0 + (i / per) as f32 * (column + 18.0), 41.0 + step * ((i % per) as f32 + 0.5));
                    self.name(cell, 10.5, x, cy, name);
                    if cell.gauge.is_some() {
                        self.meter(R::new(x + lead, cy - 2.0, column - lead - number - unit - 8.0, 4.0), cell, false);
                        self.number(cell, 12.0, x + column - number - unit, number, unit, cy);
                    } else {
                        self.number(cell, 12.0, x + lead, column - lead - unit, unit, cy);
                    }
                }
                (w, 49.0 + step * per as f32)
            }
            (Design::Card, false) => {
                let text = self.s.text.max(1.0);
                let (tile, tall) = ((76.0 * k).max(66.0) * text, 40.0 + 16.0 * text);
                let per = d.cells.len().div_ceil(lines).max(1);
                let h = 16.0 + tall * lines as f32 + 6.0 * (lines - 1) as f32;
                let size = (47.0 + per as f32 * (tile + 6.0) + 2.0, h);
                if !self.on {
                    return size;
                }
                self.c.mark(9.0, h / 2.0 - 15.0, 30.0, t.state(d.state));
                for (i, cell) in d.cells.iter().enumerate() {
                    let (x, y) = (47.0 + (i % per) as f32 * (tile + 6.0), 8.0 + (i / per) as f32 * (tall + 6.0));
                    self.c.panel(R::new(x, y, tile, tall), 9.0, t.tile, &t);
                    let cy = if self.s.icons || self.s.labels {
                        self.name(cell, 9.5, x + 7.0, y + 5.0 + 6.5 * text, tile - 12.0);
                        y + 10.0 + 18.0 * text
                    } else {
                        y + 6.0 + 11.0 * text
                    };
                    // short numbers large; names and times as large as they fit
                    let px = if cell.widest.0.len() > 6 { 11.0 } else { 15.0 };
                    let nw = self.c.measure(&cell.value.number, self.s.weight.unwrap_or(Face::Semi), px * self.s.text, 1000.0, false).0;
                    self.put(&cell.value.number, Face::Semi, px, self.s.number(cell.value.load), x + 8.0, (nw + 1.0).min(tile - 14.0), cy, LEFT);
                    self.put(cell.value.unit, Face::Sans, 9.5, t.dim, x + 10.5 + nw, tile - 11.0 - nw, cy + 1.6 * text, LEFT);
                    let low = cy + 9.5 * text;
                    if cell.past.is_some() {
                        self.spark(R::new(x + 8.0, low, tile - 16.0, y + tall - 5.0 - low), cell);
                    } else {
                        self.meter(R::new(x + 8.0, y + tall - 10.0, tile - 16.0, 3.0), cell, false);
                    }
                }
                size
            }
            (design, vertical) => {
                let dotted = matches!(design, Design::Strip | Design::Double);
                let rings = design == Design::Rings;
                let (x0, y0) = match (dotted, vertical) {
                    (true, false) => (26.0, 3.0),
                    (true, true) => (11.0, 21.0),
                    (false, true) => (if rings { 7.0 } else { 11.0 }, 6.0),
                    (false, false) => (if rings { 3.0 } else { 10.0 }, 3.0),
                };
                let (x, y) = self.flow(d, x0, y0);
                let h = if vertical { y + 7.0 } else if lines > 1 { y + 3.0 } else { BASE };
                let w = x + if dotted && !vertical { 12.0 } else { 10.0 };
                if dotted {
                    self.dot(if vertical { w / 2.0 } else { 15.0 }, if vertical { 12.0 } else { h / 2.0 }, d);
                }
                (w, h)
            }
        }
    }
}

/// Size in units (before scaling) of a design with this reading.
fn measure(probe: &mut Canvas, s: &Spec, d: &Reading) -> (f32, f32) {
    probe.dress(&s.theme);
    probe.use_font(&s.font);
    Pen { c: probe, s, on: false, dials: Vec::new() }.lay(d)
}

/// Finds how to fit all the chosen stats into `room` pixels: in more lines first, then
/// smaller, and only when that would be unreadable with fewer of them. `want` is the wished
/// number of pixels per unit. Returns the size in units and the pixels per unit.
pub fn fit(probe: &mut Canvas, s: &mut Spec, d: &mut Reading, want: f32, dpi: f32, room: (f32, f32)) -> ((f32, f32), f32) {
    let all = d.cells.len() + d.more;
    let flows = !matches!(s.design, Design::Headline | Design::Mark);
    let least = (LEAST * dpi).min(want);
    loop {
        let n = d.cells.len();
        let first = s.first_lines(n);
        let mut best = (first, (1.0, 1.0), 0.0);
        let mut target = want;
        for lines in first..=if flows { n.max(first) } else { first } {
            s.lines = lines;
            let size = measure(probe, s, d);
            let (across, along) = (room.0 / size.0, room.1 / size.1);
            if lines == first {
                // what its short side alone would allow
                target = want.min(if s.vertical { across } else { along });
            }
            let k = want.min(across).min(along);
            if k > best.2 * 1.02 {
                best = (lines, size, k);
            }
            if k >= target * 0.98 {
                break;
            }
        }
        if best.2 >= least * 0.99 || n <= 1 || !flows {
            s.lines = best.0;
            return (best.1, best.2);
        }
        d.cells.truncate(n - 1);
        d.more = all - d.cells.len();
    }
}

/// Draws what stays the same until the next reading: everything but the background and the
/// filled part of the gauges, which it returns. `scale` is device pixels per unit.
pub fn draw(c: &mut Canvas, s: &Spec, d: &Reading, scale: f32) -> Vec<Dial> {
    c.dress(&s.theme);
    c.use_font(&s.font);
    c.clear(scale);
    let mut pen = Pen { c, s, on: true, dials: Vec::new() };
    pen.lay(d);
    let dials = pen.dials;
    c.flush();
    dials
}

/// What can change from one frame to the next, besides the gauges.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct Mood {
    /// 0..1: how lit by the pointer, and by a pulse when something turns critical.
    pub hover: f32,
    pub pulse: f32,
    /// Shown by a red rim.
    pub critical: bool,
}

/// Puts a frame together: the background, the picture `draw` made, and the gauges, at the
/// levels they are passing on their way.
pub fn compose(c: &mut Canvas, picture: &Canvas, (dials, levels): (&mut [Dial], &[f32]), mood: Mood, s: &Spec, (w, h): (f32, f32), scale: f32) {
    let t = s.theme;
    c.dress(&t);
    c.clear(scale);
    let (all, radius) = (R::new(0.0, 0.0, w, h), s.radius());
    match s.background {
        // Windows passes clicks through pixels that are fully transparent; these almost are.
        Background::None => c.fill(all, radius, mix(0x0100_0000 | (t.track & 0xFF_FFFF), t.track, mood.hover)),
        _ => {
            c.fill(all, radius, alpha(t.bg, s.tint.max(0.005)));
            if mood.hover > 0.0 {
                c.fill(all, radius, fade(t.tile, mood.hover));
            }
        }
    }
    if mood.pulse > 0.0 {
        c.fill(all, radius, alpha(t.critical, 0.28 * mood.pulse));
    }
    if s.background != Background::None || mood.critical {
        let e = 1.0 / scale.max(1.0);
        c.stroke(R::new(e / 2.0, e / 2.0, w - e, h - e), radius, if mood.critical { alpha(t.critical, 0.85) } else { t.rim }, e.max(t.edge) + mood.pulse);
    }
    c.over(picture);
    for dial in dials.iter_mut() {
        dial.at = c.pixels(dial.reach().0, scale, 0.0);
        dial.under = c.lift(dial.at);
    }
    for (dial, level) in dials.iter_mut().zip(levels) {
        dial.draw(c, *level);
    }
    c.flush();
}

/// Moves the gauges of a finished frame and leaves everything else as it is. Returns whether
/// any moved far enough to see.
pub fn turn(c: &Canvas, dials: &mut [Dial], levels: &[f32], scale: f32) -> bool {
    let mut moved = false;
    for (dial, level) in dials.iter_mut().zip(levels) {
        if (level - dial.shown).abs() / 100.0 * dial.reach().1 * scale < 0.15 {
            continue;
        }
        c.put_back(dial.at, &dial.under);
        dial.draw(c, *level);
        moved = true;
    }
    c.flush();
    moved
}

/// How Settings wants a picture of the widget.
pub struct View<'a> {
    pub app_theme: &'a str,
    pub light: bool,
    pub decimals: u8,
    /// As it would be on a taskbar of the usual height.
    pub taskbar: bool,
}

/// The widget as Settings shows it: a bitmap file with transparency, drawn by the same code.
pub fn preview(shared: &Shared, cfg: &WidgetConfig, view: &View, scale: f32) -> Option<Vec<u8>> {
    start();
    let mut s = Spec::new(cfg, view.app_theme, view.light);
    if view.taskbar {
        s.dock(false);
    }
    let mut d = read(shared, cfg, view.decimals, s.design.has_history());
    let mut probe = Canvas::new(1, 1)?;
    let room = if view.taskbar { (960.0, 44.0) } else { (1840.0, 1000.0) };
    let (size, k) = fit(&mut probe, &mut s, &mut d, cfg.size as f32 / BASE, 1.0, room);
    let k = k * scale;
    let (w, h) = ((size.0 * k).ceil() as i32, (size.1 * k).ceil() as i32);
    if w > 8000 || h > 8000 {
        return None;
    }
    let (mut c, mut picture) = (Canvas::new(w, h)?, Canvas::new(w, h)?);
    let mut dials = draw(&mut picture, &s, &d, k);
    let levels: Vec<f32> = dials.iter().map(|d| d.level).collect();
    let mood = Mood { critical: d.state == "critical", ..Default::default() };
    compose(&mut c, &picture, (&mut dials, &levels), mood, &s, size, k);
    Some(c.bmp())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(cells: usize, change: impl Fn(&mut Value)) -> Reading {
        let points = [SysPoint::default(), SysPoint { cpu: 50.0, ..Default::default() }];
        let cell = |s: &'static Stat| {
            let mut v = stats::value(s.id, &stats::sample(), Some("msedge"), 1);
            change(&mut v);
            Cell::new(s, v, &points, 1)
        };
        Reading { state: "busy", title: "Busy".into(), detail: "CPU 68% · cargo".into(), cells: stats::ALL.iter().take(cells).map(cell).collect(), more: 0 }
    }

    /// Runs one share of the themes, so the tests split over the processor's cores.
    fn every_design(share: usize) {
        start();
        let mut probe = Canvas::new(1, 1).unwrap();
        let counts = [1, 2, 3, 4, 5, 6, 7, 8, 12, 18, stats::ALL.len()];
        for (i, theme) in theme_ids().enumerate().filter(|(i, _)| i % 4 == share) {
            for (design, _) in DESIGNS {
                for layout in ["horizontal", "vertical"] {
                    for labels in ["icons", "labels", "both", "none"] {
                        let cfg = WidgetConfig {
                            design: design.to_string(),
                            layout: layout.into(),
                            labels: labels.into(),
                            theme: theme.into(),
                            text_size: if i % 2 == 1 { 130.0 } else { 100.0 },
                            stretch: [1.0, 0.5, 3.0][i % 3],
                            ..Default::default()
                        };
                        for n in counts {
                            let what = format!("{design} {layout} {labels} {theme} {n}");
                            let mut s = Spec::new(&cfg, "night", false);
                            let mut d = reading(n, |_| ());
                            // on a normal screen everything chosen is there, inside it
                            let ((w, h), k) = fit(&mut probe, &mut s, &mut d, 1.0, 1.0, (1840.0, 1000.0));
                            assert!(w >= 20.0 && h >= 20.0 && w * k <= 1841.0 && h * k <= 1001.0, "{what}: {w}x{h} at {k}");
                            assert_eq!((d.more, d.cells.len()), (0, n), "{what}");
                            // other values must not move anything
                            let other = reading(n, |v| {
                                (v.number, v.level) = ("0".into(), v.level.map(|_| 0.0));
                            });
                            assert_eq!((w, h), measure(&mut probe, &s, &other), "{what}");

                            // on the taskbar it is never taller than that, and still readable
                            let mut s = Spec::new(&cfg, "night", false);
                            s.dock(layout == "vertical");
                            for bar in [48.0, 32.0] {
                                let room = if layout == "vertical" { (bar * 1.5, 700.0) } else { (1150.0, bar - 4.0) };
                                let mut d = reading(n, |_| ());
                                let ((w, h), k) = fit(&mut probe, &mut s, &mut d, 1.0, 1.0, room);
                                assert!(w * k <= room.0 + 1.0 && h * k <= room.1 + 1.0, "{what} on {bar}: {w}x{h} at {k}");
                                assert!(k >= LEAST * 0.98 || d.cells.len() == 1, "{what} on {bar}: {k}");
                                assert_eq!(d.more + d.cells.len(), n, "{what}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_design_fits_1() {
        every_design(0);
    }
    #[test]
    fn every_design_fits_2() {
        every_design(1);
    }
    #[test]
    fn every_design_fits_3() {
        every_design(2);
    }
    #[test]
    fn every_design_fits_4() {
        every_design(3);
    }

    /// Putting a frame together from its parts must look like drawing it in one go.
    #[test]
    fn layers_do_not_show() {
        start();
        let mut probe = Canvas::new(1, 1).unwrap();
        for (design, _) in DESIGNS {
            for (background, labels) in [("glass", "icons"), ("solid", "labels"), ("none", "none")] {
                let cfg = WidgetConfig { design: design.to_string(), background: background.into(), labels: labels.into(), ..Default::default() };
                let mut s = Spec::new(&cfg, "night", false);
                let mut d = reading(6, |_| ());
                let (size, k) = fit(&mut probe, &mut s, &mut d, 1.5, 1.5, (1840.0, 1000.0));
                let new = || Canvas::new((size.0 * k).ceil() as i32, (size.1 * k).ceil() as i32).unwrap();
                let (mut layered, mut picture, mut whole, empty) = (new(), new(), new(), new());
                let mut dials = draw(&mut picture, &s, &d, k);
                let (none, levels): (Vec<f32>, Vec<f32>) = dials.iter().map(|d| (0.0, d.level)).unzip();
                let mood = Mood { hover: 0.5, pulse: 0.5, critical: true };
                compose(&mut layered, &picture, (&mut dials, &levels), mood, &s, size, k);
                // gauges that moved away and came back leave no trace
                let n = (layered.size.0 * layered.size.1) as usize;
                let now = |c: &Canvas| unsafe { std::slice::from_raw_parts(c.bits, n) }.to_vec();
                let before = now(&layered);
                assert_eq!(turn(&layered, &mut dials, &none, k), levels.iter().any(|l| *l > 1.0), "{design}");
                turn(&layered, &mut dials, &levels, k);
                assert!(before == now(&layered), "{design} {background}: the gauges left a trace");
                // the same background, with everything else drawn straight onto it
                compose(&mut whole, &empty, (&mut [], &[]), mood, &s, size, k);
                whole.use_font(&s.font);
                Pen { c: &mut whole, s: &s, on: true, dials: Vec::new() }.lay(&d);
                whole.flush();
                let (a, b) = unsafe { (std::slice::from_raw_parts(layered.bits, n), std::slice::from_raw_parts(whole.bits, n)) };
                // the gauges themselves are only in the first; leave out where they are
                let far = a.iter().zip(b).filter(|(a, b)| (0..4).any(|i| ((**a >> (i * 8) & 255) as i32 - (**b >> (i * 8) & 255) as i32).abs() > 3)).count();
                let gauges = dials.len() * (30.0 * 30.0 * k * k) as usize;
                assert!(far <= gauges, "{design} {background}: {far} of {n} pixels differ");
            }
        }
    }

    #[test]
    fn one_line_stays_one_line() {
        start();
        let mut probe = Canvas::new(1, 1).unwrap();
        for design in ["strip", "rings", "trace", "bars"] {
            let mut s = Spec::new(&WidgetConfig { design: design.into(), ..Default::default() }, "night", false);
            let mut d = reading(6, |_| ());
            assert_eq!(fit(&mut probe, &mut s, &mut d, 1.0, 1.0, (1840.0, 44.0)).0.1, BASE, "{design}");
        }
    }
}
