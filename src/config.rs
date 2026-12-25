//! Settings. Everything here is editable from the Settings page and applies live,
//! except the port and the tray switch (restart).

use serde::{Deserialize, Serialize};

use crate::provider;
use crate::store::data_dir;

pub const EFFORTS: &[&str] = &["low", "medium", "high"];

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct AiConfig {
    pub enabled: bool,
    /// Who answers; see `provider.rs`.
    pub provider: String,
    /// Model for insights (hover, on demand, automatic) and digests.
    pub model: String,
    /// low | medium | high
    pub effort: String,
    /// Hard stop: no API call once this month's estimated spend reaches it.
    pub monthly_budget_usd: f64,
    /// One automatic insight when a critical finding starts (max 1 per rule per hour).
    pub auto_anomaly: bool,
    /// Hovering a row in the popup asks the AI about it after `hover_delay_ms`.
    pub hover_insights: bool,
    pub hover_delay_ms: u64,
    /// Reuse an answer for the same question within this many seconds.
    pub cache_secs: u64,
    pub digest_hourly: bool,
    /// Local time for the automatic daily digest, "HH:MM"; empty to disable.
    pub digest_daily_at: String,
    /// How the current default was chosen: "provisional" or a model-check summary.
    pub chosen_by: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            // Sends data to someone else and costs money: only when asked for.
            enabled: false,
            // Provisional until `sentio ai-check` measures it on this machine's data.
            provider: provider::ALL[0].id.into(),
            model: provider::ALL[0].models[0].id.into(),
            effort: "low".into(),
            monthly_budget_usd: 5.0,
            auto_anomaly: true,
            hover_insights: true,
            hover_delay_ms: 700,
            cache_secs: 90,
            digest_hourly: false,
            digest_daily_at: "18:00".into(),
            chosen_by: "provisional: not yet measured (run the model check)".into(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct UiConfig {
    /// Any theme in `ui/themes.css`.
    pub theme: String,
    /// full | reduced | off
    pub motion: String,
    /// Show the notification-area icon and popup (off = headless service).
    pub tray: bool,
    /// Global shortcut that toggles the popup, e.g. "Ctrl+Alt+S"; empty to disable.
    pub hotkey: String,
    /// Flash the tray icon for a few seconds when something turns critical.
    pub flash_critical: bool,
    /// Start Sentio when you sign in to Windows.
    pub start_at_login: bool,
    /// Grouping the popup and dashboard open with: app | project | process.
    pub default_mode: String,
    /// Clicking an alert or a row in the popup opens the dashboard in the browser. Off, those
    /// are plain text and the dashboard opens from the tray or widget menu only.
    pub click_opens_dashboard: bool,
    /// The popup's tiles, in order: any of `stats::ALL`.
    pub popup_stats: Vec<String>,
    /// Digits after the point in the popup and the widget: 0 or 1.
    pub decimals: u8,
}

pub const POPUP_STATS: &[&str] = &["cpu", "ram", "active", "gpu"];
pub const WIDGET_STATS: &[&str] = &["cpu", "temp", "ram", "gpu", "read", "write"];

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "night".into(),
            motion: "reduced".into(),
            tray: true,
            hotkey: "Ctrl+Alt+S".into(),
            flash_critical: true,
            start_at_login: false,
            default_mode: "app".into(),
            click_opens_dashboard: true,
            popup_stats: POPUP_STATS.iter().map(|s| s.to_string()).collect(),
            decimals: 1,
        }
    }
}

/// The floating widget (`widget.rs`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct WidgetConfig {
    pub enabled: bool,
    /// Any of `widget::DESIGNS`.
    pub design: String,
    /// horizontal | vertical
    pub layout: String,
    /// What it shows, in order: any of `stats::ALL`.
    pub metrics: Vec<String>,
    /// What names each number: icons | labels | both | none
    pub labels: String,
    /// "app" follows the app, or a theme of its own.
    pub theme: String,
    /// glass | solid | none
    pub background: String,
    /// Percent of the glass covered by the theme's own colour.
    pub tint: f64,
    /// load (by how busy each thing is) | accent | text
    pub colour: String,
    /// Percent, of everything.
    pub opacity: f64,
    /// Any installed font; empty for the theme's.
    pub font: String,
    /// auto (as the design intends) | light | bold
    pub weight: String,
    /// Percent of the design's own text size.
    pub text_size: f64,
    /// Height of a horizontal design in logical pixels; the others scale along.
    pub size: f64,
    /// Length, as a factor of the design's own.
    pub stretch: f64,
    /// popup | none
    pub on_hover: String,
    pub hover_delay_ms: u64,
    /// How long after the pointer leaves a popup opened by hovering closes.
    pub hover_close_ms: u64,
    /// Where the popup opens: auto | above | below | left | right
    pub popup_side: String,
    /// popup | ask | dashboard | settings | taskmgr | none
    pub on_click: String,
    pub on_middle_click: String,
    /// Can't be moved or resized.
    pub locked: bool,
    pub snap: bool,
    /// Above other windows.
    pub on_top: bool,
    /// May be put on the taskbar.
    pub over_taskbar: bool,
    pub hide_fullscreen: bool,
    /// Clicks go to whatever is underneath.
    pub click_through: bool,
    /// Where it is: one corner, in screen pixels. None until it has been moved.
    pub x: Option<i32>,
    pub y: Option<i32>,
    /// Which corner `x` and `y` are: its right edge, its bottom edge.
    pub from_right: bool,
    pub from_bottom: bool,
    /// Sitting on the taskbar.
    pub docked: bool,
}

impl WidgetConfig {
    pub const SIZE: (f64, f64) = (20.0, 72.0);
    pub const STRETCH: (f64, f64) = (0.5, 3.0);

    /// Back to where a new widget appears.
    pub fn forget_place(&mut self) {
        let d = Self::default();
        (self.x, self.y, self.from_right, self.from_bottom, self.docked) = (d.x, d.y, d.from_right, d.from_bottom, d.docked);
    }

    fn sanitize(&mut self) {
        let d = Self::default();
        let one_of = |v: &mut String, allowed: &[&str], or: &str| {
            if !allowed.contains(&v.as_str()) {
                *v = or.into();
            }
        };
        let designs: Vec<&str> = crate::widget::DESIGNS.iter().map(|x| x.0).collect();
        one_of(&mut self.design, &designs, &d.design);
        one_of(&mut self.layout, &["horizontal", "vertical"], &d.layout);
        // what earlier versions called them
        match self.labels.as_str() {
            "show" => self.labels = "labels".into(),
            "hide" => self.labels = "none".into(),
            _ => {}
        }
        one_of(&mut self.labels, &["icons", "labels", "both", "none"], &d.labels);
        one_of(&mut self.background, &["glass", "solid", "none"], &d.background);
        one_of(&mut self.colour, &["load", "accent", "text"], &d.colour);
        one_of(&mut self.on_hover, &["popup", "none"], &d.on_hover);
        one_of(&mut self.weight, &["auto", "light", "bold"], &d.weight);
        one_of(&mut self.popup_side, &["auto", "above", "below", "left", "right"], &d.popup_side);
        self.font = self.font.trim().chars().take(32).collect();
        self.text_size = self.text_size.clamp(80.0, 130.0);
        self.tint = self.tint.clamp(0.0, 100.0);
        self.hover_close_ms = self.hover_close_ms.clamp(100, 10_000);
        for action in [&mut self.on_click, &mut self.on_middle_click] {
            one_of(action, &["popup", "ask", "dashboard", "settings", "taskmgr", "none"], "none");
        }
        if self.theme != "app" && !crate::paint::theme_ids().any(|t| t == self.theme) {
            self.theme = d.theme;
        }
        self.metrics = crate::stats::known(&self.metrics, WIDGET_STATS);
        self.opacity = self.opacity.clamp(20.0, 100.0);
        self.size = (self.size.clamp(Self::SIZE.0, Self::SIZE.1) * 10.0).round() / 10.0;
        self.stretch = (self.stretch.clamp(Self::STRETCH.0, Self::STRETCH.1) * 100.0).round() / 100.0;
        self.hover_delay_ms = self.hover_delay_ms.clamp(100, 5000);
        if self.docked && !(self.on_top && self.over_taskbar) {
            self.docked = false;
        }
    }
}

impl Default for WidgetConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            design: "strip".into(),
            layout: "horizontal".into(),
            metrics: WIDGET_STATS.iter().map(|s| s.to_string()).collect(),
            labels: "icons".into(),
            theme: "app".into(),
            background: "glass".into(),
            tint: 78.0,
            colour: "load".into(),
            opacity: 100.0,
            font: String::new(),
            weight: "auto".into(),
            text_size: 100.0,
            size: 28.0,
            stretch: 1.0,
            on_hover: "popup".into(),
            hover_delay_ms: 500,
            hover_close_ms: 400,
            popup_side: "auto".into(),
            on_click: "popup".into(),
            on_middle_click: "taskmgr".into(),
            locked: false,
            snap: true,
            on_top: true,
            over_taskbar: true,
            hide_fullscreen: true,
            click_through: false,
            x: None,
            y: None,
            from_right: true,
            from_bottom: true,
            docked: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Thresholds {
    pub commit_warn_pct: f64,
    pub commit_crit_pct: f64,
    pub ram_avail_warn_pct: f64,
    pub cpu_busy_pct: f64,
    pub disk_latency_warn_ms: f64,
    pub disk_latency_crit_ms: f64,
    pub free_space_warn_pct: f64,
    pub time_wait_warn: u32,
    pub idle_server_hours: u64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            commit_warn_pct: 90.0,
            commit_crit_pct: 95.0,
            ram_avail_warn_pct: 10.0,
            cpu_busy_pct: 90.0,
            disk_latency_warn_ms: 50.0,
            disk_latency_crit_ms: 200.0,
            free_space_warn_pct: 10.0,
            time_wait_warn: 8000,
            idle_server_hours: 2,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub port: u16,
    pub top_n: usize,
    /// How often the widget, popup and dashboard get new data while any of them is visible.
    pub sample_ms_active: u64,
    /// Sampling interval while none of them is.
    pub sample_ms_idle: u64,
    pub history_days: i64,
    pub ui: UiConfig,
    pub widget: WidgetConfig,
    pub alerts: Thresholds,
    pub ai: AiConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: 7878,
            top_n: 5,
            sample_ms_active: 1000,
            sample_ms_idle: 10_000,
            history_days: 14,
            ui: UiConfig::default(),
            widget: WidgetConfig::default(),
            alerts: Thresholds::default(),
            ai: AiConfig::default(),
        }
    }
}

impl Config {
    /// A sample takes up to about 40 ms on a busy machine, and Windows counts CPU time in steps
    /// of 16 ms: any faster and the numbers would be noise.
    pub const UPDATE_MS: (u64, u64) = (100, 5000);

    pub fn path() -> std::path::PathBuf {
        data_dir().join("config.json")
    }

    pub fn load() -> Config {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str::<Config>(&s)
                .map(|c| c.sanitized())
                .unwrap_or_else(|e| {
                    eprintln!("sentio: ignoring invalid {}: {e}", path.display());
                    Config::default()
                }),
            Err(_) => {
                let c = Config::default();
                c.save();
                c
            }
        }
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(data_dir());
        let _ = std::fs::write(Self::path(), serde_json::to_string_pretty(self).unwrap_or_default());
    }

    /// Clamps every value into a range the service can live with.
    pub fn sanitized(mut self) -> Config {
        self.top_n = self.top_n.clamp(1, 20);
        self.sample_ms_active = self.sample_ms_active.clamp(Self::UPDATE_MS.0, Self::UPDATE_MS.1);
        self.sample_ms_idle = self.sample_ms_idle.clamp(1000, 60_000).max(self.sample_ms_active);
        self.history_days = self.history_days.clamp(1, 365);
        let ui = &mut self.ui;
        if !crate::paint::theme_ids().any(|t| t == ui.theme) {
            ui.theme = "night".into();
        }
        if !["full", "reduced", "off"].contains(&ui.motion.as_str()) {
            ui.motion = "reduced".into();
        }
        if !["app", "project", "process"].contains(&ui.default_mode.as_str()) {
            ui.default_mode = "app".into();
        }
        ui.popup_stats = crate::stats::known(&ui.popup_stats, POPUP_STATS);
        ui.decimals = ui.decimals.min(1);
        self.widget.sanitize();
        if !self.ui.click_opens_dashboard {
            for action in [&mut self.widget.on_click, &mut self.widget.on_middle_click] {
                if action == "dashboard" {
                    *action = "popup".into();
                }
            }
        }
        let ai = &mut self.ai;
        let p = provider::get(&ai.provider);
        ai.provider = p.id.into();
        if ai.model.trim().is_empty() {
            ai.model = p.models[0].id.into();
        }
        if !EFFORTS.contains(&ai.effort.as_str()) {
            ai.effort = "low".into();
        }
        ai.monthly_budget_usd = ai.monthly_budget_usd.clamp(0.0, 1000.0);
        ai.hover_delay_ms = ai.hover_delay_ms.clamp(200, 5000);
        ai.cache_secs = ai.cache_secs.clamp(0, 3600);
        let a = &mut self.alerts;
        a.commit_warn_pct = a.commit_warn_pct.clamp(50.0, 99.0);
        a.commit_crit_pct = a.commit_crit_pct.clamp(a.commit_warn_pct, 100.0);
        a.ram_avail_warn_pct = a.ram_avail_warn_pct.clamp(1.0, 50.0);
        a.cpu_busy_pct = a.cpu_busy_pct.clamp(50.0, 100.0);
        a.disk_latency_warn_ms = a.disk_latency_warn_ms.clamp(5.0, 1000.0);
        a.disk_latency_crit_ms = a.disk_latency_crit_ms.clamp(a.disk_latency_warn_ms, 5000.0);
        a.free_space_warn_pct = a.free_space_warn_pct.clamp(1.0, 50.0);
        a.idle_server_hours = a.idle_server_hours.clamp(1, 72);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_and_broken_settings_still_load() {
        // a file from before the widget existed
        let c: Config = serde_json::from_str(r#"{"port": 7878, "ui": {"theme": "nord"}}"#).unwrap();
        assert_eq!((c.ui.theme.as_str(), c.widget.enabled), ("nord", false));
        let c: Config = serde_json::from_str(
            r#"{"sample_ms_active": 5, "ui": {"theme": "gone"}, "widget": {"design": "cube", "metrics": ["fan"], "size": 900, "opacity": 0, "theme": "x", "docked": true, "over_taskbar": false}}"#,
        )
        .unwrap();
        let c = c.sanitized();
        let w = &c.widget;
        assert_eq!((c.ui.theme.as_str(), w.design.as_str(), w.theme.as_str(), w.metrics.len()), ("night", "strip", "app", 6));
        assert_eq!((w.size, w.opacity, w.docked), (72.0, 20.0, false));
        assert_eq!(c.sample_ms_active, 100);
    }
}
