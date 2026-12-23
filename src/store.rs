//! In-memory history (bounded rings) and the small on-disk record that digests read:
//! one JSON line per minute, plus one line per finding that starts or ends.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;

use serde::Serialize;
use serde_json::json;

use crate::model::*;

pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join(".sentio")
}

pub fn append_line(path: &PathBuf, line: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

#[derive(Serialize, Clone, Copy, Default)]
pub struct SysPoint {
    pub t: u64,
    pub cpu: f32,
    pub perf: f32,
    pub commit: f32,
    pub avail: f32,
    pub disk: f32,
    pub lat: f32,
    pub gpu: f32,
    pub rx: f32,
    pub tx: f32,
    pub faults: f32,
    pub temp: f32,
    /// Percent of the video memory there is.
    pub vram: f32,
    pub read: f32,
    pub write: f32,
}

#[derive(Clone, Copy, Default)]
struct GPoint {
    cpu: f32,
    mem: f32,
    io: f32,
    gpu: f32,
    faults: f32,
    handles: f32,
    conns: f32,
}

const SYS_CAP: usize = 3600;
const GROUP_CAP: usize = 120; // 10 min at 5 s
const GROUP_EVERY_MS: u64 = 5_000;
const LEAK_EVERY_MS: u64 = 30_000;
const LEAK_CAP: usize = 21; // 10 min at 30 s

pub struct History {
    pub sys: VecDeque<SysPoint>,
    /// Per mode (app, project, process): a group's key, when it was last seen, and its points.
    groups: [HashMap<String, (u64, VecDeque<GPoint>)>; 3],
    last_group: u64,
    leaks: HashMap<(u32, i64), VecDeque<u64>>,
    last_leak: u64,
}

impl History {
    pub fn new() -> Self {
        Self { sys: VecDeque::with_capacity(SYS_CAP), groups: Default::default(), last_group: 0, leaks: HashMap::new(), last_leak: 0 }
    }

    pub fn record(&mut self, sys: &System, apps: &[Group], projects: &[Group], procs: &[Proc]) {
        let d = sys.worst_disk();
        if self.sys.len() == SYS_CAP {
            self.sys.pop_front();
        }
        self.sys.push_back(SysPoint {
            t: sys.t,
            cpu: sys.cpu.util as f32,
            perf: sys.cpu.perf as f32,
            commit: sys.commit_pct() as f32,
            avail: sys.avail_pct() as f32,
            disk: d.map(|d| d.active).unwrap_or(0.0) as f32,
            lat: d.map(|d| d.latency_ms).unwrap_or(0.0) as f32,
            gpu: sys.gpu.util as f32,
            rx: sys.net.rx_bps as f32,
            tx: sys.net.tx_bps as f32,
            faults: sys.mem.page_reads_s as f32,
            temp: sys.cpu.temp.unwrap_or(0.0) as f32,
            vram: pct(sys.gpu.vram as f64, sys.gpu.vram_total as f64) as f32,
            read: sys.disks.iter().map(|d| d.read_bps).sum::<f64>() as f32,
            write: sys.disks.iter().map(|d| d.write_bps).sum::<f64>() as f32,
        });

        if sys.t.saturating_sub(self.last_group) >= GROUP_EVERY_MS {
            self.last_group = sys.t;
            for (mode, gs) in [(Mode::App, apps), (Mode::Project, projects)] {
                for g in gs {
                    let point = GPoint {
                        cpu: g.cpu as f32,
                        mem: (g.ram as f64 / 1048576.0) as f32,
                        io: (g.io / 1024.0) as f32,
                        gpu: g.gpu as f32,
                        faults: g.faults as f32,
                        handles: g.handles as f32,
                        conns: g.conns as f32,
                    };
                    self.add_point(mode, &g.key, sys.t, point);
                }
            }
            // Per-process series for the top processes, so process mode has sparklines too.
            const KEPT: usize = 60;
            let weight = |p: &Proc| p.cpu + p.private as f64 / 1e9;
            let mut top: Vec<&Proc> = procs.iter().collect();
            if top.len() > KEPT {
                top.select_nth_unstable_by(KEPT - 1, |a, b| weight(b).total_cmp(&weight(a)));
            }
            for p in top.into_iter().take(KEPT) {
                let point = GPoint {
                    cpu: p.cpu as f32,
                    mem: (p.ram as f64 / 1048576.0) as f32,
                    io: (p.io() / 1024.0) as f32,
                    gpu: p.gpu as f32,
                    faults: p.faults as f32,
                    handles: p.handles as f32,
                    conns: p.conns as f32,
                };
                self.add_point(Mode::Process, &format!("x:{}", p.pid), sys.t, point);
            }
            let cutoff = sys.t.saturating_sub(15 * 60 * 1000);
            for groups in &mut self.groups {
                groups.retain(|_, (t, _)| *t >= cutoff);
            }
        }

        if sys.t.saturating_sub(self.last_leak) >= LEAK_EVERY_MS {
            self.last_leak = sys.t;
            let live: std::collections::HashSet<(u32, i64)> = procs.iter().map(|p| (p.pid, p.create_time)).collect();
            self.leaks.retain(|k, _| live.contains(k));
            for p in procs.iter().filter(|p| p.private > 128 * 1024 * 1024) {
                let e = self.leaks.entry((p.pid, p.create_time)).or_default();
                if e.len() == LEAK_CAP {
                    e.pop_front();
                }
                e.push_back(p.private);
            }
        }
    }

    fn add_point(&mut self, mode: Mode, key: &str, t: u64, point: GPoint) {
        let groups = &mut self.groups[mode as usize];
        if !groups.contains_key(key) {
            groups.insert(key.to_string(), Default::default());
        }
        let Some((seen, points)) = groups.get_mut(key) else { return };
        *seen = t;
        if points.len() == GROUP_CAP {
            points.pop_front();
        }
        points.push_back(point);
    }

    pub fn spark(&self, mode: Mode, key: &str, res: Res) -> Vec<f32> {
        let Some((_, s)) = self.groups[mode as usize].get(key) else { return Vec::new() };
        s.iter()
            .rev()
            .take(60)
            .rev()
            .map(|p| match res {
                Res::Cpu => p.cpu,
                Res::Memory | Res::Commit => p.mem,
                Res::Io => p.io,
                Res::Gpu => p.gpu,
                Res::Faults => p.faults,
                Res::Handles => p.handles,
                Res::Net => p.conns,
            })
            .collect()
    }

    /// Processes whose private bytes rose by at least `min_growth` over the
    /// window with at least 80% of steps going up.
    pub fn leaks(&self, min_growth: u64) -> Vec<(u32, i64, u64)> {
        let mut out = Vec::new();
        for ((pid, ct), s) in &self.leaks {
            if s.len() < LEAK_CAP {
                continue;
            }
            let first = *s.front().unwrap();
            let last = *s.back().unwrap();
            if last < first + min_growth {
                continue;
            }
            let ups = s.iter().zip(s.iter().skip(1)).filter(|(a, b)| b > a).count();
            if ups * 10 >= (s.len() - 1) * 8 {
                out.push((*pid, *ct, last - first));
            }
        }
        out
    }

    pub fn since(&self, minutes: u64) -> Vec<SysPoint> {
        let cutoff = now_ms().saturating_sub(minutes * 60_000);
        self.sys.iter().filter(|p| p.t >= cutoff).copied().collect()
    }

    /// The newest points, `n` at most, none older than 10 minutes.
    pub fn newest(&self, n: usize) -> Vec<SysPoint> {
        let cutoff = now_ms().saturating_sub(10 * 60_000);
        self.sys.range(self.sys.len().saturating_sub(n)..).filter(|p| p.t >= cutoff).copied().collect()
    }
}

// ---------------------------------------------------------------- minute rollups

#[derive(Default, Clone)]
struct GroupAcc {
    cpu_sum: f64,
    io_bytes: f64,
    faults: f64,
    mem_max: u64,
    count_max: usize,
}

#[derive(Default)]
pub struct Rollup {
    minute: String,
    n: u32,
    cpu: f64,
    cpu_max: f64,
    commit: f64,
    commit_max: f64,
    avail_min: f64,
    disk: f64,
    lat_max: f64,
    gpu: f64,
    rx: f64,
    tx: f64,
    apps: HashMap<String, GroupAcc>,
    projects: HashMap<String, GroupAcc>,
}

impl Rollup {
    pub fn add(&mut self, sys: &System, apps: &[Group], projects: &[Group], dt_secs: f64) {
        let now = chrono::Local::now();
        let minute = now.format("%Y-%m-%dT%H:%M").to_string();
        if !self.minute.is_empty() && minute != self.minute {
            self.flush();
        }
        if self.minute.is_empty() || self.n == 0 {
            self.minute = minute;
            self.avail_min = 100.0;
        }
        self.n += 1;
        self.cpu += sys.cpu.util;
        self.cpu_max = self.cpu_max.max(sys.cpu.util);
        self.commit += sys.commit_pct();
        self.commit_max = self.commit_max.max(sys.commit_pct());
        self.avail_min = self.avail_min.min(sys.avail_pct());
        let d = sys.worst_disk();
        self.disk += d.map(|d| d.active).unwrap_or(0.0);
        self.lat_max = self.lat_max.max(d.map(|d| d.latency_ms).unwrap_or(0.0));
        self.gpu += sys.gpu.util;
        self.rx += sys.net.rx_bps;
        self.tx += sys.net.tx_bps;
        for (map, gs, only_projects) in [(&mut self.apps, apps, false), (&mut self.projects, projects, true)] {
            for g in gs.iter().filter(|g| !only_projects || g.kind == "project") {
                if g.cpu < 0.05 && g.io < 1024.0 && g.private < 64 * 1024 * 1024 && g.faults < 1.0 {
                    continue;
                }
                if !map.contains_key(&g.label) {
                    map.insert(g.label.clone(), GroupAcc::default());
                }
                let Some(a) = map.get_mut(&g.label) else { continue };
                a.cpu_sum += g.cpu;
                a.io_bytes += g.io * dt_secs;
                a.faults += g.faults * dt_secs;
                a.mem_max = a.mem_max.max(g.ram);
                a.count_max = a.count_max.max(g.count);
            }
        }
    }

    fn top_json(map: &HashMap<String, GroupAcc>, n: u32) -> serde_json::Value {
        let n = n.max(1) as f64;
        let mut keys: std::collections::BTreeSet<&String> = Default::default();
        let mut v: Vec<(&String, &GroupAcc)> = map.iter().collect();
        for sort in 0..3 {
            v.sort_by(|a, b| {
                let k = |g: &GroupAcc| match sort {
                    0 => g.cpu_sum,
                    1 => g.mem_max as f64,
                    _ => g.io_bytes,
                };
                k(b.1).total_cmp(&k(a.1))
            });
            keys.extend(v.iter().take(6).map(|x| x.0));
        }
        let arr: Vec<serde_json::Value> = keys
            .into_iter()
            .map(|k| {
                let g = &map[k];
                json!({"k": k, "cpu": (g.cpu_sum / n * 10.0).round() / 10.0, "mem": g.mem_max, "io": g.io_bytes.round(), "f": g.faults.round(), "n": g.count_max})
            })
            .collect();
        serde_json::Value::Array(arr)
    }

    pub fn flush(&mut self) {
        if self.n == 0 {
            return;
        }
        let n = self.n as f64;
        let r1 = |x: f64| (x * 10.0).round() / 10.0;
        let line = json!({
            "m": self.minute,
            "t": now_ms() / 1000,
            "n": self.n,
            "cpu": r1(self.cpu / n), "cpu_max": r1(self.cpu_max),
            "commit": r1(self.commit / n), "commit_max": r1(self.commit_max),
            "avail_min": r1(self.avail_min),
            "disk": r1(self.disk / n), "lat_max": r1(self.lat_max),
            "gpu": r1(self.gpu / n),
            "rx": (self.rx / n).round(), "tx": (self.tx / n).round(),
            "apps": Self::top_json(&self.apps, self.n),
            "projects": Self::top_json(&self.projects, self.n),
        });
        let day = &self.minute[..10];
        append_line(&data_dir().join("history").join(format!("{day}.jsonl")), &line.to_string());
        *self = Rollup::default();
    }
}

pub fn log_event(kind: &str, f: &Finding, dur: Option<u64>) {
    let line = json!({
        "t": now_ms() / 1000,
        "d": chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
        "ev": kind, "id": f.id, "level": f.level, "resource": f.resource,
        "title": f.title, "culprits": f.culprits, "dur_s": dur,
    });
    append_line(&data_dir().join("events.jsonl"), &line.to_string());
}
