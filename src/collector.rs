//! Samples the machine. One tick = one kernel process snapshot + a handful of PDH
//! counters + the TCP table. Rates come from deltas against the previous tick.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::classify::{self, ProjectResolver};
use crate::model::*;
use crate::win::{self, NetMeter, Pdh, ProcessSnapshotter, TcpSummary};

struct Prev {
    create_time: i64,
    cpu_time: i64,
    io_read: u64,
    io_write: u64,
    faults: u32,
    last_active: Instant,
}

#[derive(Clone, Default)]
struct Detail {
    context: Option<String>,
    own_project: Option<String>,
    fetched: Option<Instant>,
}

fn tr(label: &str, t: Instant) {
    if std::env::var_os("SENTIO_TRACE").is_some() {
        eprintln!("[trace] {label}: {} ms", t.elapsed().as_millis());
    }
}

fn add_disk_and_paging(p: &mut Pdh) {
    p.add("page_reads", r"\Memory\Page Reads/sec");
    p.add("pages_in", r"\Memory\Pages Input/sec");
    p.add("d_lat", r"\PhysicalDisk(*)\Avg. Disk sec/Transfer");
    p.add("d_idle", r"\PhysicalDisk(*)\% Idle Time");
    p.add("d_queue", r"\PhysicalDisk(*)\Current Disk Queue Length");
    p.add("d_read", r"\PhysicalDisk(*)\Disk Read Bytes/sec");
    p.add("d_write", r"\PhysicalDisk(*)\Disk Write Bytes/sec");
}

/// CPU, paging and disks from a query that has just been collected.
fn read_counters(p: &mut Pdh, sys: &mut System) {
    sys.cpu.util = p.value("cpu_util").unwrap_or(0.0).min(100.0);
    sys.cpu.perf = p.value("cpu_perf").unwrap_or(100.0);
    sys.mem.page_reads_s = p.value("page_reads").unwrap_or(0.0);
    sys.mem.pages_in_s = p.value("pages_in").unwrap_or(0.0);

    let lat = p.array("d_lat");
    let idle = p.array("d_idle");
    let dq = p.array("d_queue");
    let rd = p.array("d_read");
    let wr = p.array("d_write");
    let find = |v: &Vec<(String, f64)>, n: &str| v.iter().find(|(k, _)| k == n).map(|x| x.1).unwrap_or(0.0);
    sys.disks = lat
        .iter()
        .filter(|(name, _)| name != "_Total")
        .map(|(name, l)| Disk {
            name: disk_name(name),
            latency_ms: l * 1000.0,
            active: (100.0 - find(&idle, name)).clamp(0.0, 100.0),
            queue: find(&dq, name),
            read_bps: find(&rd, name),
            write_bps: find(&wr, name),
        })
        .collect();
}

fn memory(perf: &win::PerfInfo) -> Mem {
    Mem {
        total: perf.phys_total,
        avail: perf.phys_avail,
        commit: perf.commit_total,
        commit_limit: perf.commit_limit,
        commit_peak: perf.commit_peak,
        cache: perf.system_cache,
        kernel_paged: perf.kernel_paged,
        kernel_nonpaged: perf.kernel_nonpaged,
        ..Default::default()
    }
}

fn counts(perf: &win::PerfInfo) -> Counts {
    Counts { processes: perf.processes, threads: perf.threads, handles: perf.handles }
}

/// PDH names physical disks "0 C:" or "1 D: E:"; show the drive letters.
fn disk_name(instance: &str) -> String {
    match instance.split_once(' ') {
        Some((_, letters)) => letters.to_string(),
        None => format!("Disk {instance}"),
    }
}

pub struct Collector {
    snap: ProcessSnapshotter,
    pdh: Option<Pdh>,
    gpu: Option<Pdh>,
    prev: HashMap<u32, Prev>,
    prev_t: Option<Instant>,
    details: HashMap<(u32, i64), Detail>,
    projects: ProjectResolver,
    ncpu: usize,
    vols: Vec<Volume>,
    vols_t: Option<Instant>,
    gpu_last: HashMap<u32, f64>,
    gpu_sys: Gpu,
    net: NetMeter,
    tcp: TcpSummary,
    tcp_t: Option<Instant>,
    /// For readings between two full samples, so those keep their own averages.
    quick: Option<Pdh>,
    quick_net: NetMeter,
    quick_t: Option<Instant>,
    gpu_t: Option<Instant>,
    /// None on machines without a sensor Windows can read.
    thermal: Option<Pdh>,
    thermal_t: Option<Instant>,
    temp: Option<f64>,
    base_mhz: f64,
    card_memory: u64,
    /// Something shows the drives' temperature.
    pub want_drive_temp: bool,
    drive_t: Option<Instant>,
    drive_temp: Option<f64>,
    tick: u64,
}

impl Collector {
    pub fn new() -> Self {
        let t_new = Instant::now();
        let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let pdh = Pdh::new().map(|mut p| {
            p.add("cpu_util", r"\Processor Information(_Total)\% Processor Utility");
            p.add("cpu_perf", r"\Processor Information(_Total)\% Processor Performance");
            p.add("cpu_cores", r"\Processor Information(*)\% Processor Utility");
            add_disk_and_paging(&mut p);
            p.collect();
            p
        });
        tr("new: pdh main", t_new);
        let t_new = Instant::now();
        let gpu = Pdh::new().map(|mut p| {
            p.add("eng", r"\GPU Engine(*)\Utilization Percentage");
            p.add("ded", r"\GPU Adapter Memory(*)\Dedicated Usage");
            p.add("shr", r"\GPU Adapter Memory(*)\Shared Usage");
            p.collect();
            p
        });
        tr("new: pdh gpu", t_new);
        Self {
            snap: ProcessSnapshotter::new(),
            pdh,
            gpu,
            prev: HashMap::new(),
            prev_t: None,
            details: HashMap::new(),
            projects: ProjectResolver::new(),
            ncpu,
            vols: Vec::new(),
            vols_t: None,
            gpu_last: HashMap::new(),
            gpu_sys: Gpu::default(),
            net: NetMeter::default(),
            tcp: TcpSummary::default(),
            tcp_t: None,
            quick: None,
            quick_net: NetMeter::default(),
            quick_t: None,
            gpu_t: None,
            thermal: Pdh::new().and_then(|mut p| p.add("temp", r"\Thermal Zone Information(*)\High Precision Temperature").then_some(p)),
            thermal_t: None,
            temp: None,
            base_mhz: win::base_mhz(),
            card_memory: win::card_memory(),
            want_drive_temp: false,
            drive_t: None,
            drive_temp: None,
            tick: 0,
        }
    }

    /// `watched`: someone is looking. Otherwise the slow-changing parts (GPU engines,
    /// TCP table, project folders) are refreshed less often; `gpu` asks for that one anyway.
    pub fn sample(&mut self, watched: bool, gpu: bool) -> (System, Vec<Proc>) {
        self.tick += 1;
        let now = Instant::now();
        let dt = self.prev_t.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        self.prev_t = Some(now);

        let raws = self.snap.snapshot();
        tr("snapshot", now);
        let t = Instant::now();
        if watched || self.tcp_t.is_none_or(|t| now.duration_since(t).as_secs() >= 15) {
            self.tcp = win::tcp_summary();
            self.tcp_t = Some(now);
        }
        let perf = win::perf_info();
        tr("tcp+perf", t);
        let t = Instant::now();
        if watched || gpu || self.tick % 3 == 1 {
            self.sample_gpu();
        }
        tr("gpu", t);

        // ---- per process rates
        let wall_100ns = dt * 10_000_000.0 * self.ncpu as f64;
        let mut procs: Vec<Proc> = Vec::with_capacity(raws.len());
        let mut seen: HashMap<u32, Prev> = HashMap::with_capacity(raws.len());
        for r in &raws {
            let prev = self.prev.get(&r.pid).filter(|p| p.create_time == r.create_time);
            let (cpu, io_r, io_w, faults, last_active) = match prev {
                Some(p) if dt > 0.0 => {
                    let dcpu = (r.cpu_time - p.cpu_time).max(0) as f64;
                    let cpu = (dcpu / wall_100ns * 100.0).min(100.0);
                    let la = if dcpu > 0.0 { now } else { p.last_active };
                    (
                        cpu,
                        r.io_read.saturating_sub(p.io_read) as f64 / dt,
                        r.io_write.saturating_sub(p.io_write) as f64 / dt,
                        r.hard_faults.saturating_sub(p.faults) as f64 / dt,
                        la,
                    )
                }
                _ => (0.0, 0.0, 0.0, 0.0, now),
            };
            seen.insert(
                r.pid,
                Prev {
                    create_time: r.create_time,
                    cpu_time: r.cpu_time,
                    io_read: r.io_read,
                    io_write: r.io_write,
                    faults: r.hard_faults,
                    last_active,
                },
            );
            let stem = classify::stem(&r.name);
            let net = self.tcp.per_pid.get(&r.pid);
            procs.push(Proc {
                pid: r.pid,
                ppid: r.ppid,
                name: r.name.clone(),
                label: r.name.clone(),
                family: classify::family(&stem, &r.name),
                app: String::new(),
                project: None,
                context: None,
                cpu,
                ram: r.working_set_private,
                private: r.private_bytes,
                ws: r.working_set,
                io_read: io_r,
                io_write: io_w,
                faults,
                gpu: self.gpu_last.get(&r.pid).copied().unwrap_or(0.0),
                handles: r.handles,
                threads: r.threads,
                conns: net.map(|n| n.established + n.other).unwrap_or(0),
                listen: net.map(|n| n.listen.clone()).unwrap_or_default(),
                started: win::filetime_to_unix(r.create_time),
                idle_secs: now.duration_since(last_active).as_secs(),
                create_time: r.create_time,
            });
        }
        self.prev = seen;

        let t = Instant::now();
        self.enrich(&mut procs, now, if watched { 30 } else { 120 });
        tr("enrich", t);
        let t = Instant::now();

        // ---- system
        let mut sys = System {
            t: now_ms(),
            cpu: Cpu { cores: self.ncpu, ..Default::default() },
            mem: memory(&perf),
            gpu: self.gpu_sys.clone(),
            net: Net {
                established: self.tcp.established,
                time_wait: self.tcp.time_wait,
                listening: self.tcp.listening,
                ..Default::default()
            },
            counts: counts(&perf),
            uptime_s: win::uptime_secs(),
            ..Default::default()
        };
        let (ac, battery) = win::power();
        sys.on_ac = ac;
        sys.battery = battery;
        if battery.is_some() {
            (sys.battery_watts, sys.battery_left_s) = win::battery_flow();
        }
        sys.cpu.queue = self.snap.ready_threads as f64;
        (sys.net.rx_bps, sys.net.tx_bps) = self.net.sample();

        if let Some(p) = self.pdh.as_mut() {
            p.collect();
            read_counters(p, &mut sys);
            sys.cpu.max_core = p
                .array("cpu_cores")
                .into_iter()
                .filter(|(n, _)| !n.contains("_Total"))
                .map(|(_, v)| v.min(100.0))
                .fold(0.0, f64::max);
        }
        self.cpu_extras(&mut sys, now);
        self.video_memory(&mut sys);

        if self.vols_t.map(|t| now.duration_since(t).as_secs() >= 30).unwrap_or(true) {
            self.vols = win::volumes().into_iter().map(|(mount, free, total)| Volume { mount, free, total }).collect();
            self.vols_t = Some(now);
        }
        sys.volumes = self.vols.clone();
        tr("pdh+vols", t);

        (sys, procs)
    }

    /// The machine's own readings, without the process list: a tenth of the work of a full
    /// sample, for updates that come faster than processes are worth re-reading.
    pub fn quick(&mut self, sys: &mut System, gpu: bool) {
        let now = Instant::now();
        if self.quick.is_none() {
            self.quick = Pdh::new().map(|mut p| {
                p.add("cpu_util", r"\Processor Information(_Total)\% Processor Utility");
                p.add("cpu_perf", r"\Processor Information(_Total)\% Processor Performance");
                add_disk_and_paging(&mut p);
                p
            });
        }
        // After a pause the counters would average over all of it: start afresh instead.
        let running = self.quick_t.replace(now).is_some_and(|t| now.duration_since(t) < Duration::from_secs(6));
        let net = self.quick_net.sample();
        if let Some(p) = self.quick.as_mut() {
            p.collect();
            if running {
                read_counters(p, sys);
                (sys.net.rx_bps, sys.net.tx_bps) = net;
            }
        }
        let perf = win::perf_info();
        sys.mem = Mem { page_reads_s: sys.mem.page_reads_s, pages_in_s: sys.mem.pages_in_s, ..memory(&perf) };
        sys.counts = counts(&perf);
        // Windows needs a moment to say anything useful about the GPU, and asking costs the most.
        if gpu && self.gpu_t.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(450)) {
            self.sample_gpu();
            sys.gpu = self.gpu_sys.clone();
            self.video_memory(sys);
        }
        self.cpu_extras(sys, now);
        sys.t = now_ms();
        tr("quick", now);
    }

    fn video_memory(&self, sys: &mut System) {
        let g = &mut sys.gpu;
        // Windows lets built-in graphics borrow up to half of the RAM.
        (g.vram, g.vram_total) = if self.card_memory > 0 { (g.dedicated, self.card_memory) } else { (g.dedicated + g.shared, sys.mem.total / 2) };
    }

    /// Fills in what the counters only give indirectly: the clock speed and the temperature.
    fn cpu_extras(&mut self, sys: &mut System, now: Instant) {
        sys.cpu.mhz = self.base_mhz * sys.cpu.perf / 100.0;
        // A temperature moves slowly; once a second is plenty.
        if self.thermal_t.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(900)) {
            self.thermal_t = Some(now);
            if let Some(p) = self.thermal.as_mut() {
                p.collect();
                // tenths of a kelvin; the hottest zone is the one that matters
                self.temp = p.array("temp").into_iter().map(|x| x.1 / 10.0 - 273.15).filter(|c| (1.0..130.0).contains(c)).reduce(f64::max);
                if self.temp.is_none() && self.tick > 5 {
                    self.thermal = None;
                }
            }
        }
        sys.cpu.temp = self.temp;
        if self.want_drive_temp && self.drive_t.is_none_or(|t| now.duration_since(t).as_secs() >= 10) {
            self.drive_t = Some(now);
            self.drive_temp = win::drive_temp();
        }
        sys.drive_temp = self.drive_temp.filter(|_| self.want_drive_temp);
    }

    fn sample_gpu(&mut self) {
        self.gpu_t = Some(Instant::now());
        let Some(g) = self.gpu.as_mut() else { return };
        g.collect();
        // Task Manager semantics: per engine type, sum the engines; a process's
        // GPU % is its busiest engine type.
        let mut per_pid: HashMap<u32, HashMap<String, f64>> = HashMap::new();
        let mut per_type: HashMap<String, f64> = HashMap::new();
        for (name, v) in g.array("eng") {
            if v <= 0.0 {
                continue;
            }
            let pid = name
                .strip_prefix("pid_")
                .and_then(|s| s.split('_').next())
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            let ty = name.rsplit("engtype_").next().unwrap_or("?").to_string();
            *per_pid.entry(pid).or_default().entry(ty.clone()).or_default() += v;
            *per_type.entry(ty).or_default() += v;
        }
        self.gpu_last = per_pid
            .into_iter()
            .map(|(pid, m)| (pid, m.into_values().fold(0.0, f64::max).min(100.0)))
            .collect();
        let (engine, util) = per_type
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or_else(|| ("3D".into(), 0.0));
        self.gpu_sys = Gpu {
            util: util.min(100.0),
            engine,
            dedicated: g.array("ded").iter().map(|x| x.1).sum::<f64>() as u64,
            shared: g.array("shr").iter().map(|x| x.1).sum::<f64>() as u64,
            ..Default::default()
        };
    }

    /// Context ("vite"), project (repo) and app attribution. Details are fetched
    /// once per process and refreshed now and then for dev tools (shells `cd`).
    fn enrich(&mut self, procs: &mut [Proc], now: Instant, refresh_secs: u64) {
        let live: std::collections::HashSet<(u32, i64)> = procs.iter().map(|p| (p.pid, p.create_time)).collect();
        self.details.retain(|k, _| live.contains(k));

        for p in procs.iter_mut() {
            let stem = classify::stem(&p.name);
            if !classify::is_dev(&stem) {
                continue;
            }
            let key = (p.pid, p.create_time);
            let stale = self
                .details
                .get(&key)
                .and_then(|d| d.fetched)
                .map(|t| now.duration_since(t).as_secs() >= refresh_secs)
                .unwrap_or(true);
            if stale {
                let d = win::proc_detail(p.pid, true);
                let context = d.cmdline.as_deref().and_then(|c| classify::context(&stem, c));
                let own_project = d.cwd.as_deref().and_then(|c| self.projects.resolve(c));
                self.details.insert(key, Detail { context, own_project, fetched: Some(now) });
            }
            if let Some(d) = self.details.get(&key) {
                p.context = d.context.clone();
                p.project = d.own_project.clone();
            }
        }

        // Inherit project from ancestors; charge helpers to their parent's family.
        let index: HashMap<u32, usize> = procs.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
        let snapshot: Vec<(u32, i64, Option<String>, String, String)> = procs
            .iter()
            .map(|p| (p.ppid, p.create_time, p.project.clone(), p.family.clone(), classify::stem(&p.name)))
            .collect();
        for (i, p) in procs.iter_mut().enumerate() {
            let is_helper = classify::is_helper(&snapshot[i].4);
            let mut app = if is_helper { None } else { Some(p.family.clone()) };
            let mut project = p.project.clone();
            let mut cur = i;
            for _ in 0..10 {
                if project.is_some() && app.is_some() {
                    break;
                }
                let (ppid, ct, _, _, _) = &snapshot[cur];
                let Some(&pi) = index.get(ppid) else { break };
                // A parent must be older than its child, or the pid was reused.
                if pi == cur || snapshot[pi].1 > *ct {
                    break;
                }
                if project.is_none() {
                    project = snapshot[pi].2.clone();
                }
                if app.is_none() && !classify::is_helper(&snapshot[pi].4) {
                    app = Some(snapshot[pi].3.clone());
                }
                cur = pi;
            }
            p.app = app.unwrap_or_else(|| p.family.clone());
            p.project = project;
            p.label = match &p.context {
                Some(c) => format!("{} · {}", p.name.trim_end_matches(".exe"), c),
                None => p.name.trim_end_matches(".exe").to_string(),
            };
        }
    }
}
