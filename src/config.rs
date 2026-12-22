//! Settings. Everything here is editable from the Settings page and applies live,
//! except the port and the tray switch (restart).

use serde::{Deserialize, Serialize};

use crate::store::data_dir;

/// Models the Settings page offers, cheapest first: (id, label, input $/MTok, output $/MTok).
pub const MODELS: &[(&str, &str, f64, f64)] = &[
    ("claude-haiku-5-5", "Claude Haiku 5.5", 0.10, 0.50),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5", 2.0, 10.0),
    ("claude-opus-5-5", "Claude Opus 5.5", 4.0, 20.0),
];
pub const EFFORTS: &[&str] = &["low", "medium", "high"];

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct AiConfig {
    pub enabled: bool,
    /// Model for insights (hover, on demand, automatic) and digests.
    pub model: String,
    /// low | medium | high
    pub effort: String,
    /// Hard stop: no API call once this month's estimated spend reaches it.
    pub monthly_budget_usd: f64,
    /// One automatic insight when a critical finding starts (max 1 per rule per hour).
    pub auto_anomaly: bool,
    /// Hovering a row in the popup asks Claude about it after `hover_delay_ms`.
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
            enabled: true,
            // Provisional until `sentio ai-check` measures it on this machine's data.
            model: "claude-haiku-5-5".into(),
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
    /// night | day | tokyo | mocha | dracula | nord | github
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
}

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
    /// Sampling interval while the popup or dashboard is open.
    pub sample_ms_active: u64,
    /// Sampling interval while nobody is looking.
    pub sample_ms_idle: u64,
    pub history_days: i64,
    pub ui: UiConfig,
    pub alerts: Thresholds,
    pub ai: AiConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: 7878,
            top_n: 5,
            sample_ms_active: 1000,
            sample_ms_idle: 5000,
            history_days: 14,
            ui: UiConfig::default(),
            alerts: Thresholds::default(),
            ai: AiConfig::default(),
        }
    }
}

impl Config {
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
        self.sample_ms_active = self.sample_ms_active.clamp(500, 10_000);
        self.sample_ms_idle = self.sample_ms_idle.clamp(1000, 60_000).max(self.sample_ms_active);
        self.history_days = self.history_days.clamp(1, 365);
        let ui = &mut self.ui;
        if !["night", "day", "tokyo", "mocha", "dracula", "nord", "github"].contains(&ui.theme.as_str()) {
            ui.theme = "night".into();
        }
        if !["full", "reduced", "off"].contains(&ui.motion.as_str()) {
            ui.motion = "reduced".into();
        }
        if !["app", "project", "process"].contains(&ui.default_mode.as_str()) {
            ui.default_mode = "app".into();
        }
        let ai = &mut self.ai;
        if ai.model.trim().is_empty() {
            ai.model = AiConfig::default().model;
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

/// Price per million tokens (input, output). Unknown models are priced high on purpose.
pub fn price(model: &str) -> (f64, f64) {
    MODELS
        .iter()
        .find(|m| model.starts_with(m.0))
        .map(|m| (m.2, m.3))
        .unwrap_or(match model {
            m if m.starts_with("claude-opus") => (5.0, 25.0),
            m if m.starts_with("claude-sonnet") => (3.0, 15.0),
            m if m.starts_with("claude-haiku") => (1.0, 5.0),
            m if m.starts_with("claude-fable-5-2") => (8.0, 40.0),
            _ => (10.0, 50.0),
        })
}
