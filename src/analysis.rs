//! Turning a sample into answers: groups, top-N per resource, findings and a headline.

use std::collections::HashMap;
use std::time::Instant;

use crate::classify;
use crate::config::Thresholds;
use crate::model::*;
use crate::store::History;

pub fn group(procs: &[Proc], mode: Mode) -> Vec<Group> {
    // What to group by: (kind, name), or the pid for single processes.
    let mut map: HashMap<(&'static str, &str, u32), Group> = HashMap::new();
    for p in procs {
        let by = match mode {
            Mode::App => ("app", &*p.app, 0),
            Mode::Project => match &p.project {
                Some(pr) => ("project", &**pr, 0),
                None => ("app", &*p.app, 0),
            },
            Mode::Process => ("process", "", p.pid),
        };
        let g = map.entry(by).or_insert_with(|| {
            let (kind, name, _) = by;
            let (key, label) = match kind {
                "app" => (format!("a:{name}"), name),
                "project" => (format!("p:{name}"), name),
                _ => (format!("x:{}", p.pid), &*p.label),
            };
            Group { key, label: label.to_string(), kind, ..Default::default() }
        });
        g.count += 1;
        g.cpu += p.cpu;
        g.ram += p.ram;
        g.private += p.private;
        g.ws += p.ws;
        g.io += p.io();
        g.gpu += p.gpu;
        g.faults += p.faults;
        g.handles += p.handles as u64;
        g.threads += p.threads as u64;
        g.conns += p.conns as u64;
        for port in &p.listen {
            if !g.listen.contains(port) {
                g.listen.push(*port);
            }
        }
        g.pids.push(p.pid);
    }
    let mut v: Vec<Group> = map.into_values().collect();
    for g in &mut v {
        g.gpu = g.gpu.min(100.0);
        g.listen.sort_unstable();
    }
    v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
    v
}

fn total_for(res: Res, sys: &System, procs: &[Proc]) -> f64 {
    match res {
        Res::Cpu | Res::Gpu => 100.0,
        Res::Memory => sys.mem.total as f64,
        Res::Commit => sys.mem.commit_limit as f64,
        Res::Handles => sys.counts.handles as f64,
        _ => procs.iter().map(|p| res.of_proc(p)).sum(),
    }
}

fn floor(res: Res) -> f64 {
    match res {
        Res::Cpu | Res::Gpu => 0.05,
        Res::Memory | Res::Commit => 1024.0 * 1024.0,
        Res::Io => 1024.0,
        Res::Faults => 0.5,
        Res::Handles | Res::Net => 0.5,
    }
}

pub fn top(
    groups: &[Group],
    procs: &[Proc],
    res: Res,
    n: usize,
    sys: &System,
    hist: Option<(&History, Mode)>,
) -> Vec<TopItem> {
    let total = total_for(res, sys, procs).max(1e-9);
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut gs: Vec<&Group> = groups.iter().filter(|g| res.of_group(g) >= floor(res)).collect();
    gs.sort_by(|a, b| res.of_group(b).total_cmp(&res.of_group(a)));
    gs.truncate(n);
    gs.into_iter()
        .map(|g| {
            let value = res.of_group(g);
            let mut members: Vec<Member> = g
                .pids
                .iter()
                .filter_map(|pid| by_pid.get(pid))
                .map(|p| Member { pid: p.pid, label: p.label.to_string(), value: res.of_proc(p) })
                .collect();
            members.sort_by(|a, b| b.value.total_cmp(&a.value));
            members.truncate(3);
            let spark = hist.map(|(h, m)| h.spark(m, &g.key, res)).unwrap_or_default();
            TopItem {
                key: g.key.clone(),
                label: g.label.clone(),
                kind: g.kind,
                count: g.count,
                value,
                share: (value / total).clamp(0.0, 1.0),
                display: res.fmt(value),
                members,
                spark,
            }
        })
        .collect()
}

fn culprits(apps: &[Group], res: Res, n: usize) -> Vec<String> {
    let mut v: Vec<&Group> = apps.iter().collect();
    v.sort_by(|a, b| res.of_group(b).total_cmp(&res.of_group(a)));
    v.into_iter()
        .take(n)
        .filter(|g| res.of_group(g) >= floor(res))
        .map(|g| {
            if g.count > 1 {
                format!("{} {} ({} procs)", g.label, res.fmt(res.of_group(g)), g.count)
            } else {
                format!("{} {}", g.label, res.fmt(res.of_group(g)))
            }
        })
        .collect()
}

struct RuleState {
    since: Instant,
    active_at: Option<u64>,
}

/// Debounced rules: a condition must hold for its hold time before it shows,
/// so one spike doesn't light anything up.
pub struct Rules {
    states: HashMap<String, RuleState>,
    active: HashMap<String, Finding>,
}

pub struct RuleOutcome {
    pub findings: Vec<Finding>,
    pub started: Vec<Finding>,
    pub ended: Vec<(Finding, u64)>,
}

struct Cand {
    id: String,
    level: &'static str,
    resource: &'static str,
    hold: u64,
    title: String,
    detail: String,
    culprits: Vec<String>,
}

impl Rules {
    pub fn new() -> Self {
        Self { states: HashMap::new(), active: HashMap::new() }
    }

    pub fn evaluate(&mut self, sys: &System, procs: &[Proc], apps: &[Group], hist: &History, th: &Thresholds) -> RuleOutcome {
        let mut c: Vec<Cand> = Vec::new();
        let gb = |b: u64| b as f64 / 1024.0 / 1024.0 / 1024.0;

        // Memory: commit is what actually fails allocations.
        let commit = sys.commit_pct();
        if commit >= th.commit_warn_pct {
            c.push(Cand {
                id: "commit".into(),
                level: if commit >= th.commit_crit_pct { "crit" } else { "warn" },
                resource: "memory",
                hold: if commit >= th.commit_crit_pct { 5 } else { 10 },
                title: format!("Committed memory at {commit:.1}% of its limit"),
                detail: format!(
                    "{:.1} of {:.1} GB committed. At 100% allocations fail: builds and node processes crash with out-of-memory even if RAM looks free.",
                    gb(sys.mem.commit), gb(sys.mem.commit_limit)
                ),
                culprits: culprits(apps, Res::Commit, 3),
            });
        }
        let avail = sys.avail_pct();
        if avail < th.ram_avail_warn_pct {
            c.push(Cand {
                id: "ram".into(),
                level: if avail < th.ram_avail_warn_pct / 2.0 { "crit" } else { "warn" },
                resource: "memory",
                hold: 10,
                title: format!("Only {:.1} GB RAM available ({avail:.0}%)", gb(sys.mem.avail)),
                detail: "Windows is trimming working sets; expect paging and stalls.".into(),
                culprits: culprits(apps, Res::Memory, 3),
            });
        }
        if sys.mem.page_reads_s > 150.0 {
            c.push(Cand {
                id: "paging".into(),
                level: if sys.mem.page_reads_s > 500.0 { "crit" } else { "warn" },
                resource: "memory",
                hold: 15,
                title: format!("Paging from disk ~{:.0} reads/s", sys.mem.page_reads_s),
                detail: "Memory is being read back from the pagefile: everything slows down.".into(),
                culprits: culprits(apps, Res::Faults, 3),
            });
        }

        // CPU
        if sys.cpu.queue > 2.0 * sys.cpu.cores as f64 {
            c.push(Cand {
                id: "cpu_queue".into(),
                level: "crit",
                resource: "cpu",
                hold: 15,
                title: format!("CPU oversubscribed: {:.0} threads waiting for {} cores", sys.cpu.queue, sys.cpu.cores),
                detail: "More parallel jobs than cores; throughput drops from context switching. Lower -j / worker counts.".into(),
                culprits: culprits(apps, Res::Cpu, 3),
            });
        } else if sys.cpu.util > th.cpu_busy_pct {
            c.push(Cand {
                id: "cpu_busy".into(),
                level: "warn",
                resource: "cpu",
                hold: 30,
                title: format!("CPU saturated at {:.0}%", sys.cpu.util),
                detail: "Sustained for over 30 s.".into(),
                culprits: culprits(apps, Res::Cpu, 3),
            });
        }
        if sys.cpu.util > 50.0 && sys.cpu.perf > 0.0 && sys.cpu.perf < 70.0 {
            c.push(Cand {
                id: "throttle".into(),
                level: "warn",
                resource: "cpu",
                hold: 30,
                title: format!("CPU throttled to {:.0}% of base clock", sys.cpu.perf),
                detail: if sys.on_ac {
                    "Busy but slow: thermal or power-plan limit. Check cooling and set the power mode to Best performance.".into()
                } else {
                    "On battery: the power plan is capping the clock. Plug in for full speed.".into()
                },
                culprits: culprits(apps, Res::Cpu, 2),
            });
        }

        // Disk
        if let Some(d) = sys.worst_disk() {
            if d.latency_ms > th.disk_latency_warn_ms {
                c.push(Cand {
                    id: format!("disk_lat:{}", d.name),
                    level: if d.latency_ms > th.disk_latency_crit_ms { "crit" } else { "warn" },
                    resource: "disk",
                    hold: 15,
                    title: format!("{} drive responding in {:.0} ms", d.name, d.latency_ms),
                    detail: format!("{:.0}% busy, queue {:.1}. Builds, installs and git all wait on this.", d.active, d.queue),
                    culprits: culprits(apps, Res::Io, 3),
                });
            } else if d.active > 95.0 {
                c.push(Cand {
                    id: format!("disk_busy:{}", d.name),
                    level: "warn",
                    resource: "disk",
                    hold: 20,
                    title: format!("{} drive {:.0}% busy", d.name, d.active),
                    detail: format!("Latency {:.0} ms, queue {:.1}.", d.latency_ms, d.queue),
                    culprits: culprits(apps, Res::Io, 3),
                });
            }
        }
        for v in &sys.volumes {
            let pct_free = pct(v.free as f64, v.total as f64);
            if pct_free < th.free_space_warn_pct || v.free < 10 * 1024 * 1024 * 1024 {
                let crit = pct_free < th.free_space_warn_pct / 2.0 || v.free < 5 * 1024 * 1024 * 1024;
                c.push(Cand {
                    id: format!("vol:{}", v.mount),
                    level: if crit { "crit" } else { "warn" },
                    resource: "disk",
                    hold: 0,
                    title: format!("{} has {:.1} GB free ({pct_free:.0}%)", v.mount, gb(v.free)),
                    detail: "Worktrees, node_modules, Docker layers and caches fill disks fast; a full disk corrupts builds.".into(),
                    culprits: vec![],
                });
            }
        }

        // Network
        if sys.net.time_wait > th.time_wait_warn {
            c.push(Cand {
                id: "time_wait".into(),
                level: if sys.net.time_wait > th.time_wait_warn * 7 / 4 { "crit" } else { "warn" },
                resource: "net",
                hold: 10,
                title: format!("{} sockets in TIME_WAIT", sys.net.time_wait),
                detail: "Ephemeral port pressure: tests and dev servers may fail with EADDRINUSE or connect errors.".into(),
                culprits: culprits(apps, Res::Net, 3),
            });
        }

        // Per process: leaks and handle hogs
        for p in procs {
            // pid 4 is the kernel: its handle count is normally huge and nothing can act on it.
            if p.handles > 20_000 && p.pid != 4 {
                c.push(Cand {
                    id: format!("handles:{}:{}", p.pid, p.create_time),
                    level: if p.handles > 50_000 { "crit" } else { "warn" },
                    resource: "handles",
                    hold: 30,
                    title: format!("{} holds {} handles", p.label, p.handles),
                    detail: "Likely a leak (runaway watchers or child processes that never exit).".into(),
                    culprits: vec![format!("pid {}", p.pid)],
                });
            }
        }
        for (pid, ct, growth) in hist.leaks(512 * 1024 * 1024) {
            if let Some(p) = procs.iter().find(|p| p.pid == pid && p.create_time == ct) {
                c.push(Cand {
                    id: format!("leak:{pid}:{ct}"),
                    level: "warn",
                    resource: "memory",
                    hold: 0,
                    title: format!("{} grew {} in 10 min and keeps climbing", p.label, bytes(growth as f64)),
                    detail: format!("Now {} private. Steady growth with no drop usually means a leak.", bytes(p.private as f64)),
                    culprits: vec![format!("pid {}", p.pid)],
                });
            }
        }

        // Developer-specific
        if let Some(def) = apps.iter().find(|g| g.label == "Defender")
            && def.cpu > 10.0 {
                c.push(Cand {
                    id: "defender".into(),
                    level: "info",
                    resource: "cpu",
                    hold: 60,
                    title: format!("Defender scanning at {:.0}% CPU", def.cpu),
                    detail: "It scans every file a build writes. Exclude your repos and package caches (npm, pip, cargo) from real-time scanning.".into(),
                    culprits: vec![],
                });
            }
        if let Some(wsl) = apps.iter().find(|g| g.label == "WSL / VM") {
            let held = wsl.ws.max(wsl.private);
            if held > 8 * 1024 * 1024 * 1024 {
                c.push(Cand {
                    id: "wsl".into(),
                    level: "info",
                    resource: "memory",
                    hold: 0,
                    title: format!("WSL / Docker VM holding {}", bytes(held as f64)),
                    detail: "The VM keeps memory it no longer needs. Cap it with memory= in %USERPROFILE%\\.wslconfig, or `wsl --shutdown` when idle.".into(),
                    culprits: vec![],
                });
            }
        }
        // Windows itself always runs 80+ service hosts; that is not a pile of orphaned workers.
        for g in apps.iter().filter(|g| g.count > 80 && !g.label.starts_with("Windows ")) {
            c.push(Cand {
                id: format!("swarm:{}", g.label),
                level: "info",
                resource: "cpu",
                hold: 30,
                title: format!("{} running {} processes", g.label, g.count),
                detail: format!("{} private in total. Orphaned workers often pile up after crashed runs.", bytes(g.private as f64)),
                culprits: vec![],
            });
        }
        let stale: Vec<&Proc> = procs
            .iter()
            .filter(|p| !p.listen.is_empty() && p.idle_secs > th.idle_server_hours * 3600 && classify::is_dev(&classify::stem(&p.name)))
            .collect();
        if !stale.is_empty() {
            let ports: Vec<String> = stale.iter().flat_map(|p| p.listen.iter().map(|x| x.to_string())).take(8).collect();
            c.push(Cand {
                id: "stale_servers".into(),
                level: "info",
                resource: "net",
                hold: 0,
                title: format!("{} dev server(s) idle for {}h+ holding ports {}", stale.len(), th.idle_server_hours, ports.join(", ")),
                detail: format!("{} private between them.", bytes(stale.iter().map(|p| p.private as f64).sum())),
                culprits: stale.iter().take(4).map(|p| format!("{} (pid {})", p.label, p.pid)).collect(),
            });
        }

        // ---- debounce and transitions
        let now = Instant::now();
        let unix = now_ms() / 1000;
        let ids: std::collections::HashSet<String> = c.iter().map(|x| x.id.clone()).collect();
        let mut started = Vec::new();
        let mut ended = Vec::new();
        self.states.retain(|k, _| ids.contains(k));
        let gone: Vec<String> = self.active.keys().filter(|k| !ids.contains(*k)).cloned().collect();
        for k in gone {
            if let Some(f) = self.active.remove(&k) {
                let dur = unix.saturating_sub(f.since);
                ended.push((f, dur));
            }
        }
        for cand in c {
            let st = self.states.entry(cand.id.clone()).or_insert(RuleState { since: now, active_at: None });
            if now.duration_since(st.since).as_secs() < cand.hold {
                continue;
            }
            let since = *st.active_at.get_or_insert(unix);
            let f = Finding {
                id: cand.id.clone(),
                level: cand.level,
                resource: cand.resource,
                title: cand.title,
                detail: cand.detail,
                culprits: cand.culprits,
                since,
            };
            if !self.active.contains_key(&cand.id) {
                started.push(f.clone());
            }
            self.active.insert(cand.id, f);
        }
        let mut findings: Vec<Finding> = self.active.values().cloned().collect();
        let rank = |l: &str| match l {
            "crit" => 0,
            "warn" => 1,
            _ => 2,
        };
        findings.sort_by(|a, b| rank(a.level).cmp(&rank(b.level)).then(a.since.cmp(&b.since)));
        RuleOutcome { findings, started, ended }
    }
}

pub fn headline(sys: &System, apps: &[Group], findings: &[Finding]) -> Headline {
    let scores = Scores {
        cpu: sys.cpu.util,
        memory: sys.commit_pct().max(sys.ram_pct()),
        disk: sys.worst_disk().map(disk_score).unwrap_or(0.0),
        gpu: sys.gpu.util,
    };
    let list = [("cpu", scores.cpu), ("memory", scores.memory), ("disk", scores.disk), ("gpu", scores.gpu)];
    let (res, val) = list.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
    // Findings arrive sorted, most serious first.
    let crit = findings.first().filter(|f| f.level == "crit");
    let warn = findings.first().filter(|f| f.level == "warn");
    // A busy CPU is normal on a dev box; only memory or disk exhaustion (or a
    // critical finding such as an oversubscribed run queue) is "critical".
    let hard = matches!(res, "memory" | "disk");
    let state = if crit.is_some() || (hard && val >= 90.0) {
        "critical"
    } else if val >= 75.0 || warn.is_some() {
        "strained"
    } else if val >= 50.0 {
        "busy"
    } else {
        "calm"
    };
    // When a finding is what set the colour, say that finding: "CPU 12%" must not
    // stand next to a critical icon that is really about a full disk.
    if let Some(f) = crit.or(warn.filter(|_| val < 75.0)) {
        return Headline { state, resource: Some(f.resource), text: f.title.clone(), scores };
    }
    let r = match res {
        "cpu" => Res::Cpu,
        "memory" => Res::Memory,
        "disk" => Res::Io,
        _ => Res::Gpu,
    };
    let lead = culprits(apps, r, 1).into_iter().next();
    let what = match res {
        "cpu" => format!("CPU {}%", short(sys.cpu.util, 1)),
        // The score is whichever of commit and physical RAM is fuller: name that one.
        "memory" if sys.ram_pct() > sys.commit_pct() => format!("RAM {}% in use", short(sys.ram_pct(), 1)),
        "memory" => format!("{}% of memory committed", short(sys.commit_pct(), 1)),
        "disk" => sys
            .worst_disk()
            .map(|d| format!("Disk {}% active, {} ms", short(d.active, 1), short(d.latency_ms, 1)))
            .unwrap_or_else(|| "Disk".into()),
        _ => format!("GPU {}%", short(sys.gpu.util, 1)),
    };
    let text = if state == "calm" {
        format!("Calm · CPU {}% · RAM {}%", short(sys.cpu.util, 1), short(sys.ram_pct(), 1))
    } else {
        match lead {
            Some(l) => format!("{what} · {l}"),
            None => what,
        }
    };
    Headline { state, resource: (state != "calm").then_some(res), text, scores }
}
