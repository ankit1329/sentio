//! The sampling loop and the shared state every reader (API, SSE, AI) sees.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ai::Ai;
use crate::analysis::{self, Rules};
use crate::collector::Collector;
use crate::config::Config;
use crate::model::*;
use crate::store::{self, History, Rollup};

pub struct Snapshot {
    pub seq: u64,
    pub system: System,
    pub procs: Vec<Proc>,
    pub apps: Vec<Group>,
    pub projects: Vec<Group>,
    pub findings: Vec<Finding>,
    pub headline: Headline,
    pub me: SelfStats,
}

impl Snapshot {
    fn empty() -> Self {
        Snapshot {
            seq: 0,
            system: System::default(),
            procs: vec![],
            apps: vec![],
            projects: vec![],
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

    pub fn is_active(&self) -> bool {
        self.clients.load(Ordering::Relaxed) > 0 || now_ms().saturating_sub(self.last_hit.load(Ordering::Relaxed)) < 20_000
    }

    fn publish(&self, s: Snapshot) {
        let seq = s.seq;
        *self.snap.write().unwrap() = Arc::new(s);
        *self.seq.lock().unwrap() = seq;
        self.tick.notify_all();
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
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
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
            match by_pid.get(&cur.ppid) {
                // A parent must be older than its child, or the pid was reused.
                Some(&parent) if parent.create_time <= cur.create_time => cur = parent,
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

pub fn run(shared: Arc<Shared>) {
    let mut col = Collector::new();
    let mut rules = Rules::new();
    let mut rollup = Rollup::default();
    let my_pid = std::process::id();
    let mut seq = 0u64;
    let mut last = Instant::now();
    let mut last_digest_check = String::new();
    let mut auto_check_tried = false;
    let mut efficient = false;
    // The start-up clean-up covers today; repeat it whenever the date changes.
    let mut cleaned_on = chrono::Local::now().format("%Y-%m-%d").to_string();

    // Prime the rate counters so the first published sample has real numbers.
    col.sample(true);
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
        let dt = t0.duration_since(last).as_secs_f64();
        last = t0;

        let (sys, procs) = col.sample(active);
        let apps = analysis::group(&procs, Mode::App);
        let projects = analysis::group(&procs, Mode::Project);
        let cfg = shared.cfg();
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
        let headline = analysis::headline(&sys, &apps, &outcome.findings);
        let interval = if active { cfg.sample_ms_active } else { cfg.sample_ms_idle };
        let me = own_usage(&procs, my_pid, interval);

        shared.hist.write().unwrap().record(&sys, &apps, &projects, &procs);
        rollup.add(&sys, &apps, &projects, dt);

        seq += 1;
        let crit_started: Vec<Finding> = outcome.started.iter().filter(|f| f.level == "crit").cloned().collect();
        shared.publish(Snapshot { seq, system: sys, procs, apps, projects, findings: outcome.findings, headline, me });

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
            // check once, by itself, as soon as Claude credentials exist.
            if !auto_check_tried && cfg.ai.enabled && cfg.ai.chosen_by.starts_with("provisional") && crate::ai::has_credentials() && crate::aieval::last().is_null() {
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

        if !active && seq.is_multiple_of(20) {
            crate::win::trim_working_set();
        }

        // Sleep, but wake at once when someone opens the dashboard.
        let spent = t0.elapsed();
        let wait = Duration::from_millis(interval).saturating_sub(spent);
        let (m, cv) = &shared.wake;
        let g = m.lock().unwrap();
        let (mut g, _) = cv.wait_timeout_while(g, wait, |woken| !*woken).unwrap();
        *g = false;
    }
}
