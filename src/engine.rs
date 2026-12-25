//! The sampling loop and the shared state every reader (API, SSE, AI) sees.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ai::Ai;
use crate::analysis::{self, Rules};
use crate::collector::Collector;
use crate::config::Config;
use crate::model::*;
use crate::stats::need;
use crate::store::{self, History, Rollup};

pub struct Snapshot {
    pub seq: u64,
    pub system: System,
    /// Shared with the snapshots around it: only a full sample reads these again.
    pub procs: Arc<Vec<Proc>>,
    pub apps: Arc<Vec<Group>>,
    pub projects: Arc<Vec<Group>>,
    pub findings: Vec<Finding>,
    pub headline: Headline,
    pub me: SelfStats,
}

impl Snapshot {
    fn empty() -> Self {
        Snapshot {
            seq: 0,
            system: System::default(),
            procs: Arc::default(),
            apps: Arc::default(),
            projects: Arc::default(),
            findings: vec![],
            headline: Headline { state: "calm", text: "Starting…".into(), ..Default::default() },
            me: SelfStats::default(),
        }
    }

    pub fn groups(&self, mode: Mode) -> std::borrow::Cow<'_, [Group]> {
        match mode {
            Mode::App => std::borrow::Cow::Borrowed(&self.apps),
            Mode::Project => std::borrow::Cow::Borrowed(&self.projects),
            Mode::Process => std::borrow::Cow::Owned(analysis::group(&self.procs, Mode::Process)),
        }
    }
}

pub struct Shared {
    cfg: RwLock<Config>,
    /// Fixed at start: changing the port needs a restart.
    pub port: u16,
    snap: RwLock<Arc<Snapshot>>,
    pub hist: RwLock<History>,
    seq: Mutex<u64>,
    tick: Condvar,
    pub clients: AtomicUsize,
    last_hit: AtomicU64,
    /// What the floating widget shows, as `stats::need` bits; 0 while it is off or hidden.
    widget: AtomicU8,
    wake: (Mutex<bool>, Condvar),
    pub quit: AtomicBool,
    /// Why the popup shortcut is not working, if it is not (shown in Settings).
    pub hotkey_error: Mutex<Option<String>>,
    pub ai: Ai,
    pub started: Instant,
}

impl Shared {
    pub fn new(cfg: Config) -> Arc<Self> {
        Arc::new(Self {
            ai: Ai::new(cfg.ai.clone()),
            port: cfg.port,
            cfg: RwLock::new(cfg),
            snap: RwLock::new(Arc::new(Snapshot::empty())),
            hist: RwLock::new(History::new()),
            seq: Mutex::new(0),
            tick: Condvar::new(),
            clients: AtomicUsize::new(0),
            last_hit: AtomicU64::new(0),
            widget: AtomicU8::new(0),
            wake: (Mutex::new(false), Condvar::new()),
            quit: AtomicBool::new(false),
            hotkey_error: Mutex::new(None),
            started: Instant::now(),
        })
    }

    pub fn cfg(&self) -> Config {
        self.cfg.read().unwrap().clone()
    }

    /// Applies settings live and saves them. Returns what was stored.
    pub fn set_cfg(&self, c: Config) -> Config {
        // A new port is saved but only takes effect after a restart.
        let c = c.sanitized();
        self.ai.set_cfg(c.ai.clone());
        *self.cfg.write().unwrap() = c.clone();
        c.save();
        crate::desktop::poke();
        let (m, cv) = &self.wake;
        *m.lock().unwrap() = true;
        cv.notify_all();
        c
    }

    pub fn current(&self) -> Arc<Snapshot> {
        self.snap.read().unwrap().clone()
    }

    /// Blocks until a snapshot newer than `after` exists, or the timeout passes.
    pub fn wait_next(&self, after: u64, timeout: Duration) -> u64 {
        let g = self.seq.lock().unwrap();
        let (g, _) = self.tick.wait_timeout_while(g, timeout, |s| *s <= after).unwrap();
        *g
    }

    /// Marks someone as looking: sampling speeds up, and wakes now if it was idle.
    pub fn touch(&self) {
        let was_idle = !self.is_active();
        self.last_hit.store(now_ms(), Ordering::Relaxed);
        if was_idle {
            let (m, cv) = &self.wake;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
    }

    /// The widget came into view, left it, or shows something else now.
    pub fn widget_needs(&self, what: u8) {
        if self.widget.swap(what, Ordering::Relaxed) == 0 && what > 0 {
            let (m, cv) = &self.wake;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
    }

    pub fn is_active(&self) -> bool {
        self.clients.load(Ordering::Relaxed) > 0 || now_ms().saturating_sub(self.last_hit.load(Ordering::Relaxed)) < 20_000
    }

    /// Sleeps until the next sample is due, or until someone starts looking.
    fn rest(&self, wait: Duration) {
        let (m, cv) = &self.wake;
        let g = m.lock().unwrap();
        let (mut g, _) = cv.wait_timeout_while(g, wait, |woken| !*woken).unwrap();
        *g = false;
    }

    fn publish(&self, s: Snapshot) {
        let seq = s.seq;
        *self.snap.write().unwrap() = Arc::new(s);
        *self.seq.lock().unwrap() = seq;
        self.tick.notify_all();
        crate::widget::nudge();
        crate::popup::nudge();
    }

    /// Stops the service at the next opportunity.
    pub fn stop(&self) {
        self.quit.store(true, Ordering::Relaxed);
        self.touch();
        crate::desktop::poke();
    }

    /// The payload the dashboard, the stream and `sentio top --json` share.
    pub fn view(&self, mode: Mode, n: usize) -> Value {
        let s = self.current();
        let groups = s.groups(mode);
        let hist = self.hist.read().unwrap();
        let mut tops = serde_json::Map::new();
        for r in Res::ALL {
            let items = analysis::top(&groups, &s.procs, r, n, &s.system, Some((&hist, mode)));
            tops.insert(r.key().into(), serde_json::to_value(items).unwrap_or(Value::Null));
        }
        json!({
            "seq": s.seq,
            "mode": mode.key(),
            "top_n": n,
            "system": s.system,
            "headline": s.headline,
            "findings": s.findings,
            "tops": tops,
            "me": s.me,
            "processes": s.procs.len(),
            "ai": self.ai.status(),
            "ui": self.cfg().ui,
            "uptime_s": self.started.elapsed().as_secs(),
        })
    }
}

/// What Sentio itself costs: every Sentio process and the console hosts under them.
fn own_usage(procs: &[Proc], my_pid: u32, sample_ms: u64) -> SelfStats {
    let mut total = SelfStats { sample_ms, ..SelfStats::default() };
    let Some(me) = procs.iter().find(|p| p.pid == my_pid) else { return total };
    let ours = |p: &Proc| {
        let mut cur = p;
        for _ in 0..8 {
            if cur.name.eq_ignore_ascii_case(&me.name) {
                return true;
            }
            // Only follow console hosts, so a browser opened for the dashboard is not counted.
            if !cur.name.eq_ignore_ascii_case("conhost.exe") {
                return false;
            }
            match procs.iter().find(|p| p.pid == cur.ppid) {
                // A parent must be older than its child, or the pid was reused.
                Some(parent) if parent.create_time <= cur.create_time => cur = parent,
                _ => return false,
            }
        }
        false
    };
    for p in procs.iter().filter(|p| ours(p)) {
        total.cpu += p.cpu;
        total.private += p.private;
        total.ws += p.ws;
    }
    total
}

/// How often to read the machine, and how often all its processes too.
/// Processes are read at most once a second for the dashboard, every two seconds for the
/// popup, and no more often than when idle if only the widget is up: they are most of the
/// cost, and the numbers it shows do not need them.
fn pace(cfg: &Config, active: bool, dashboard: bool, widget: bool) -> (Duration, Duration) {
    let (update, idle) = (cfg.sample_ms_active, cfg.sample_ms_idle);
    let (every, full) = match (active, widget) {
        (true, _) => (update, update.max(if dashboard { 1000 } else { 2000 })),
        (false, true) => (update, idle),
        _ => (idle, idle),
    };
    (Duration::from_millis(every), Duration::from_millis(full))
}

#[cfg(test)]
#[path = "showcase.rs"]
mod showcase;

pub fn run(shared: Arc<Shared>) {
    let mut col = Collector::new();
    let mut rules = Rules::new();
    let mut rollup = Rollup::default();
    let my_pid = std::process::id();
    let mut seq = 0u64;
    let mut last = Instant::now();
    let mut fulls = 0u64;
    let mut summed_up = Instant::now();
    let mut last_digest_check = String::new();
    let mut auto_check_tried = false;
    let mut efficient = false;
    // The start-up clean-up covers today; repeat it whenever the date changes.
    let mut cleaned_on = chrono::Local::now().format("%Y-%m-%d").to_string();

    // Prime the rate counters so the first published sample has real numbers.
    col.sample(true, true);
    std::thread::sleep(Duration::from_millis(600));

    loop {
        if shared.quit.load(Ordering::Relaxed) {
            rollup.flush();
            // Close open incidents, or digests would call them "ongoing" for ever.
            let now = now_ms() / 1000;
            for f in &shared.current().findings {
                store::log_event("end", f, Some(now.saturating_sub(f.since)));
            }
            break;
        }
        let active = shared.is_active();
        if efficient == active {
            efficient = !active;
            crate::win::set_efficiency(efficient);
        }
        let t0 = Instant::now();
        let cfg = shared.cfg();
        let widget = shared.widget.load(Ordering::Relaxed);
        let (every, full) = pace(&cfg, active, shared.clients.load(Ordering::Relaxed) > 0, widget > 0);
        let needs = widget | if active { need::ALL } else { 0 };
        let shows = |ids: &[String]| ids.iter().any(|i| i == "ssd");
        col.want_drive_temp = (active && shows(&cfg.ui.popup_stats)) || (widget > 0 && shows(&cfg.widget.metrics));
        seq += 1;

        // Between full samples only the machine's own numbers are new.
        if fulls > 0 && t0.duration_since(last) + every / 2 < full {
            let was = shared.current();
            let mut system = was.system.clone();
            col.quick(&mut system, needs);
            // The line at the top must agree with the numbers under it, but stay readable.
            let mut headline = was.headline.clone();
            if active && t0.duration_since(summed_up) + every / 2 >= Duration::from_secs(1) {
                headline = analysis::headline(&system, &was.apps, &was.findings);
                summed_up = t0;
            }
            shared.publish(Snapshot {
                seq,
                system,
                procs: was.procs.clone(),
                apps: was.apps.clone(),
                projects: was.projects.clone(),
                findings: was.findings.clone(),
                headline,
                me: was.me.clone(),
            });
            shared.rest(every.saturating_sub(t0.elapsed()));
            continue;
        }
        fulls += 1;
        let dt = t0.duration_since(last).as_secs_f64();
        last = t0;

        let (sys, procs) = col.sample(active, needs & need::GPU != 0);
        let apps = analysis::group(&procs, Mode::App);
        let projects = analysis::group(&procs, Mode::Project);
        let outcome = {
            let hist = shared.hist.read().unwrap();
            rules.evaluate(&sys, &procs, &apps, &hist, &cfg.alerts)
        };
        for f in &outcome.started {
            store::log_event("start", f, None);
        }
        for (f, d) in &outcome.ended {
            store::log_event("end", f, Some(*d));
        }
        let mut headline = analysis::headline(&sys, &apps, &outcome.findings);
        let me = own_usage(&procs, my_pid, every.as_millis() as u64);

        shared.hist.write().unwrap().record(&sys, &apps, &projects, &procs);
        rollup.add(&sys, &apps, &projects, dt);

        // History and alerts use the averages since the last full sample; what is shown is as
        // recent as the updates in between.
        let mut system = sys;
        if every < full {
            col.quick(&mut system, needs);
        }
        if active {
            headline = analysis::headline(&system, &apps, &outcome.findings);
        }
        summed_up = t0;
        let crit_started: Vec<Finding> = outcome.started.iter().filter(|f| f.level == "crit").cloned().collect();
        shared.publish(Snapshot {
            seq,
            system,
            procs: procs.into(),
            apps: apps.into(),
            projects: projects.into(),
            findings: outcome.findings,
            headline,
            me,
        });
        // the tray icon's colour and tooltip
        crate::desktop::poke();

        for f in crit_started {
            shared.ai.auto_insight(&shared, &f);
        }

        // Scheduled digests, checked once a minute.
        let minute = chrono::Local::now().format("%H:%M").to_string();
        if minute != last_digest_check {
            last_digest_check = minute.clone();
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            if today != cleaned_on {
                cleaned_on = today;
                crate::digest::housekeeping(cfg.history_days);
            }
            // The default model is provisional until it has been measured: run the model
            // check once, by itself, as soon as there are credentials.
            if !auto_check_tried && cfg.ai.enabled && cfg.ai.chosen_by.starts_with("provisional") && crate::provider::get(&cfg.ai.provider).has_credentials() && crate::aieval::last().is_null() {
                auto_check_tried = true;
                let s = shared.clone();
                std::thread::spawn(move || {
                    if let Err(e) = crate::aieval::run(&s, true) {
                        store::append_line(&store::data_dir().join("sentio.log"), &format!("model check: {e}"));
                    }
                });
            }
            let ai = &cfg.ai;
            if !ai.digest_daily_at.is_empty() && minute == ai.digest_daily_at {
                shared.ai.digest_in_background(&shared, "day");
            }
            if ai.digest_hourly && minute.ends_with(":00") {
                shared.ai.digest_in_background(&shared, "hour");
            }
        }

        if !active && fulls.is_multiple_of(20) {
            crate::win::trim_working_set();
        }

        shared.rest(every.saturating_sub(t0.elapsed()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_are_read_no_more_than_needed() {
        let ms = |update, active, dashboard, widget| {
            let cfg = Config { sample_ms_active: update, sample_ms_idle: 5000, ..Default::default() };
            let (every, full) = pace(&cfg, active, dashboard, widget);
            (every.as_millis(), full.as_millis())
        };
        assert_eq!(ms(100, true, true, true), (100, 1000));
        assert_eq!(ms(1000, true, false, true), (1000, 2000));
        assert_eq!(ms(3000, true, false, false), (3000, 3000));
        assert_eq!(ms(100, false, false, true), (100, 5000));
        assert_eq!(ms(5000, false, false, true), (5000, 5000));
        assert_eq!(ms(100, false, false, false), (5000, 5000));
    }
}
