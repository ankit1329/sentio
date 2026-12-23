//! Samples the machine. One tick = one kernel process snapshot + a few counters asked of
//! whoever keeps them. Rates come from deltas against the previous tick.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::classify::{self, ProjectResolver};
use crate::model::*;
use crate::stats::need;
use crate::win::{self, DiskMeter, NetMeter, Pdh, ProcRaw, ProcessSnapshotter, TcpSummary};

/// What stays true of a process while it lives, and its counters at the last sample. Kept
/// so that a sample only does the sums that change.
struct Known {
    create_time: i64,
    cpu_time: i64,
    io_read: u64,
    io_write: u64,
    faults: u32,
    last_active: Instant,
    name: Arc<str>,
    /// Lower case, without ".exe".
    stem: String,
    family: Arc<str>,
    label: Arc<str>,
    dev: bool,
    helper: bool,
    context: Option<Arc<str>>,
    own_project: Option<Arc<str>>,
    fetched: Option<Instant>,
    /// Its place in the last sample, and which one that was.
    index: usize,
    tick: u64,
}

impl Known {
    fn new(r: &ProcRaw, name: String, now: Instant) -> Known {
        let stem = classify::stem(&name);
        Known {
            create_time: r.create_time,
            cpu_time: r.cpu_time,
            io_read: r.io_read,
            io_write: r.io_write,
            faults: r.hard_faults,
            last_active: now,
            family: classify::family(&stem, &name).into(),
            label: name.trim_end_matches(".exe").into(),
            dev: classify::is_dev(&stem),
            helper: classify::is_helper(&stem),
            name: name.into(),
            stem,
            context: None,
            own_project: None,
            fetched: None,
            index: 0,
            tick: 0,
        }
    }
}

/// What only Windows' performance counters know. The first one a program opens can take many
/// seconds, so they are opened aside and join in when ready; there are readings without them.
struct Counters {
    cpu: Option<Pdh>,
    gpu: Option<Pdh>,
    thermal: Option<Pdh>,
}

impl Counters {
    fn open() -> Counters {
        let cpu = cpu_counters(true);
        let gpu = Pdh::new().map(|mut p| {
            p.add("eng", r"\GPU Engine(*)\Utilization Percentage");
            p.add("ded", r"\GPU Adapter Memory(*)\Dedicated Usage");
            p.add("shr", r"\GPU Adapter Memory(*)\Shared Usage");
            p.collect();
            p
        });
        let thermal = Pdh::new().and_then(|mut p| p.add("temp", r"\Thermal Zone Information(*)\High Precision Temperature").then_some(p));
        Counters { cpu, gpu, thermal }
    }
}

/// `cores`: also how busy each core is.
fn cpu_counters(cores: bool) -> Option<Pdh> {
    let mut p = Pdh::new()?;
    p.add("cpu_util", r"\Processor Information(_Total)\% Processor Utility");
    p.add("cpu_perf", r"\Processor Information(_Total)\% Processor Performance");
    if cores {
        p.add("cpu_cores", r"\Processor Information(*)\% Processor Utility");
    }
    p.collect();
    Some(p)
}

/// The machine's own counters. Full samples and the quick readings between them each have
/// their own, so each averages over its own interval.
#[derive(Default)]
struct Meters {
    cpu: Option<Pdh>,
    /// Idle and total processor time, which stand in until `cpu` is there.
    times: Option<(u64, u64)>,
    net: NetMeter,
    disks: DiskMeter,
    /// Page reads and pages read, and when.
    paging: Option<(u32, u32, Instant)>,
    /// When it last ran, and for what.
    last: Option<(Instant, u8)>,
}

impl Meters {
    /// Reads what is in `needs`; the rest of `sys` stays as it was. After a pause longer than
    /// `longest` the counters would average over all of it: they only start afresh then.
    fn read(&mut self, sys: &mut System, needs: u8, longest: Duration) {
        let now = Instant::now();
        let going = self.last.replace((now, needs)).is_some_and(|(t, had)| now.duration_since(t) < longest && needs & !had == 0);
        if let Some(p) = self.cpu.as_mut() {
            p.collect();
            if going {
                sys.cpu.util = p.value("cpu_util").unwrap_or(0.0).min(100.0);
                sys.cpu.perf = p.value("cpu_perf").unwrap_or(100.0);
                let cores = p.array("cpu_cores").into_iter().filter(|(n, _)| !n.contains("_Total")).map(|(_, v)| v.min(100.0));
                sys.cpu.max_core = cores.reduce(f64::max).unwrap_or(sys.cpu.max_core);
            }
        } else if let Some((idle, total)) = win::processor_times()
            && let Some((i, t)) = self.times.replace((idle, total)).filter(|x| going && total > x.1)
        {
            sys.cpu.util = (100.0 - 100.0 * idle.saturating_sub(i) as f64 / (total - t) as f64).clamp(0.0, 100.0);
            sys.cpu.max_core = sys.cpu.util;
        }
        if needs & need::NET != 0 {
            let rates = self.net.sample();
            if going {
                (sys.net.rx_bps, sys.net.tx_bps) = rates;
            }
        }
        if needs & need::DISK != 0 {
            let rates = self.disks.sample();
            if going {
                sys.disks = rates
                    .into_iter()
                    .map(|d| Disk { name: d.name, active: d.active, latency_ms: d.latency_ms, queue: d.queue, read_bps: d.read_bps, write_bps: d.write_bps })
                    .collect();
            }
        }
        if let Some(m) = win::memory_now() {
            (sys.mem.avail, sys.mem.commit, sys.mem.commit_limit, sys.mem.commit_peak) = (m.avail, m.commit, m.commit_limit, m.commit_peak);
            (sys.mem.kernel_paged, sys.mem.kernel_nonpaged) = (m.kernel_paged, m.kernel_nonpaged);
            if let Some((reads, pages, t)) = self.paging.replace((m.page_reads, m.pages_in, now)).filter(|_| going) {
                let dt = now.duration_since(t).as_secs_f64().max(1e-3);
                sys.mem.page_reads_s = m.page_reads.wrapping_sub(reads) as f64 / dt;
                sys.mem.pages_in_s = m.pages_in.wrapping_sub(pages) as f64 / dt;
            }
        }
    }
}

pub struct Collector {
    /// The counters, while they are being opened.
    opening: Option<Receiver<Counters>>,
    snap: ProcessSnapshotter,
    meters: Meters,
    /// For readings between two full samples.
    quick: Option<Meters>,
    gpu: Option<Pdh>,
    known: HashMap<u32, Known>,
    prev_t: Option<Instant>,
    projects: ProjectResolver,
    ncpu: usize,
    vols: Vec<Volume>,
    vols_t: Option<Instant>,
    gpu_last: HashMap<u32, f64>,
    gpu_sys: Gpu,
    gpu_t: Option<Instant>,
    tcp: TcpSummary,
    tcp_t: Option<Instant>,
    tcp_buf: Vec<u32>,
    /// RAM installed and used as file cache.
    ram: (u64, u64),
    ram_t: Instant,
    /// None on machines without a sensor Windows can read.
    thermal: Option<Pdh>,
    thermal_t: Option<Instant>,
    /// The tick the sensor joined in.
    thermal_from: u64,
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
        let (done, opening) = channel();
        let _ = std::thread::Builder::new().name("counters".into()).spawn(move || _ = done.send(Counters::open()));
        Self {
            opening: Some(opening),
            snap: ProcessSnapshotter::new(),
            meters: Meters::default(),
            quick: None,
            gpu: None,
            known: HashMap::new(),
            prev_t: None,
            projects: ProjectResolver::new(),
            ncpu: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
            vols: Vec::new(),
            vols_t: None,
            gpu_last: HashMap::new(),
            gpu_sys: Gpu::default(),
            gpu_t: None,
            tcp: TcpSummary::default(),
            tcp_t: None,
            tcp_buf: Vec::new(),
            ram: win::ram_and_cache(),
            ram_t: Instant::now(),
            thermal: None,
            thermal_t: None,
            thermal_from: 0,
            temp: None,
            base_mhz: win::base_mhz(),
            card_memory: win::card_memory(),
            want_drive_temp: false,
            drive_t: None,
            drive_temp: None,
            tick: 0,
        }
    }

    /// Waits for the counters, when the very first readings must be complete.
    pub fn wait_for_counters(&mut self) {
        if let Some(c) = self.opening.take().and_then(|o| o.recv().ok()) {
            self.join(c);
        }
    }

    fn join(&mut self, c: Counters) {
        (self.meters.cpu, self.gpu, self.thermal) = (c.cpu, c.gpu, c.thermal);
        self.thermal_from = self.tick;
    }

    /// `watched`: someone is looking. Otherwise the slow-changing parts (GPU engines,
    /// TCP table, project folders) are refreshed less often; `gpu` asks for that one anyway.
    pub fn sample(&mut self, watched: bool, gpu: bool) -> (System, Vec<Proc>) {
        self.tick += 1;
        match self.opening.as_ref().map(|o| o.try_recv()) {
            Some(Ok(c)) => {
                self.opening = None;
                self.join(c);
            }
            Some(Err(TryRecvError::Disconnected)) => self.opening = None,
            _ => {}
        }
        let now = Instant::now();
        let dt = self.prev_t.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        self.prev_t = Some(now);

        let raws = self.snap.snapshot();
        let due = |t: Option<Instant>, ms: u64| t.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(ms));
        // Connections come and go slowly, and listing them costs more than all the counters.
        if due(self.tcp_t, if watched { 2500 } else { 15_000 }) {
            self.tcp = win::tcp_summary(&mut self.tcp_buf);
            self.tcp_t = Some(now);
        }
        if watched || gpu || self.tick % 2 == 1 {
            self.sample_gpu();
        }
        if watched && due(Some(self.ram_t), 10_000) {
            (self.ram, self.ram_t) = (win::ram_and_cache(), now);
        }
        let procs = self.processes(&raws, now, dt, if watched { 30 } else { 120 });

        // ---- system
        let mut sys = System {
            t: now_ms(),
            cpu: Cpu { cores: self.ncpu, perf: 100.0, ..Default::default() },
            mem: Mem { total: self.ram.0, cache: self.ram.1, ..Default::default() },
            gpu: self.gpu_sys.clone(),
            net: Net {
                established: self.tcp.established,
                time_wait: self.tcp.time_wait,
                listening: self.tcp.listening,
                ..Default::default()
            },
            counts: Counts { processes: self.snap.totals.0, threads: self.snap.totals.1, handles: self.snap.totals.2 },
            uptime_s: win::uptime_secs(),
            ..Default::default()
        };
        (sys.on_ac, sys.battery) = win::power();
        if sys.battery.is_some() {
            (sys.battery_watts, sys.battery_left_s) = win::battery_flow();
        }
        sys.cpu.queue = self.snap.ready_threads as f64;
        self.meters.read(&mut sys, need::ALL, Duration::MAX);
        self.cpu_extras(&mut sys, now, true);
        self.video_memory(&mut sys);

        if due(self.vols_t, 30_000) {
            self.vols = win::volumes().into_iter().map(|(mount, free, total)| Volume { mount, free, total }).collect();
            self.vols_t = Some(now);
        }
        sys.volumes = self.vols.clone();
        (sys, procs)
    }

    /// Every process with its rates, its names and who it works for. Details are fetched once
    /// per process and refreshed now and then for dev tools (shells `cd`).
    fn processes(&mut self, raws: &[ProcRaw], now: Instant, dt: f64, refresh_secs: u64) -> Vec<Proc> {
        let wall_100ns = dt * 10_000_000.0 * self.ncpu as f64;
        let mut procs: Vec<Proc> = Vec::with_capacity(raws.len());
        for (index, r) in raws.iter().enumerate() {
            let fresh = || Known::new(r, self.snap.name(r), now);
            let k = self.known.entry(r.pid).or_insert_with(fresh);
            if k.create_time != r.create_time {
                // the pid was used again
                *k = fresh();
            }
            let per_sec = |v: u64| if dt > 0.0 { v as f64 / dt } else { 0.0 };
            let busy = (r.cpu_time - k.cpu_time).max(0) as f64;
            if busy > 0.0 {
                k.last_active = now;
            }
            let (io_read, io_write) = (per_sec(r.io_read.saturating_sub(k.io_read)), per_sec(r.io_write.saturating_sub(k.io_write)));
            let faults = per_sec(r.hard_faults.saturating_sub(k.faults) as u64);
            (k.cpu_time, k.io_read, k.io_write, k.faults) = (r.cpu_time, r.io_read, r.io_write, r.hard_faults);
            (k.index, k.tick) = (index, self.tick);

            // Context ("vite") and project (repo)
            if k.dev && k.fetched.is_none_or(|t| now.duration_since(t).as_secs() >= refresh_secs) {
                let d = win::proc_detail(r.pid, true);
                k.context = d.cmdline.as_deref().and_then(|c| classify::context(&k.stem, c)).map(Into::into);
                k.own_project = d.cwd.as_deref().and_then(|c| self.projects.resolve(c)).map(Into::into);
                k.fetched = Some(now);
                let plain = k.name.trim_end_matches(".exe");
                k.label = match &k.context {
                    Some(c) => format!("{plain} · {c}").into(),
                    None => plain.into(),
                };
            }

            let net = self.tcp.per_pid.get(&r.pid);
            procs.push(Proc {
                pid: r.pid,
                ppid: r.ppid,
                name: k.name.clone(),
                label: k.label.clone(),
                family: k.family.clone(),
                app: k.family.clone(),
                project: k.own_project.clone(),
                context: k.context.clone(),
                cpu: if dt > 0.0 { (busy / wall_100ns * 100.0).min(100.0) } else { 0.0 },
                ram: r.working_set_private,
                private: r.private_bytes,
                ws: r.working_set,
                io_read,
                io_write,
                faults,
                gpu: self.gpu_last.get(&r.pid).copied().unwrap_or(0.0),
                handles: r.handles,
                threads: r.threads,
                conns: net.map(|n| n.established + n.other).unwrap_or(0),
                listen: net.map(|n| n.listen.clone()).unwrap_or_default(),
                started: win::filetime_to_unix(r.create_time),
                idle_secs: now.duration_since(k.last_active).as_secs(),
                create_time: r.create_time,
            });
        }
        let tick = self.tick;
        self.known.retain(|_, k| k.tick == tick);

        // Inherit the project from ancestors; charge helpers to their parent's family.
        for p in &mut procs {
            let Some(own) = self.known.get(&p.pid) else { continue };
            let (mut app, mut project) = ((!own.helper).then_some(&own.family), own.own_project.as_ref());
            let (mut pid, mut ppid, mut born) = (p.pid, p.ppid, own.create_time);
            for _ in 0..10 {
                if project.is_some() && app.is_some() {
                    break;
                }
                let Some(parent) = self.known.get(&ppid) else { break };
                // A parent must be older than its child, or the pid was reused.
                if ppid == pid || parent.create_time > born {
                    break;
                }
                project = project.or(parent.own_project.as_ref());
                app = app.or((!parent.helper).then_some(&parent.family));
                (pid, ppid, born) = (ppid, raws[parent.index].ppid, parent.create_time);
            }
            p.app = app.unwrap_or(&own.family).clone();
            p.project = project.cloned();
        }
        procs
    }

    /// The machine's own readings, without the process list: a small part of the work of a
    /// full sample, for updates that come faster than processes are worth re-reading. Reads
    /// only what is in `needs`.
    pub fn quick(&mut self, sys: &mut System, needs: u8) {
        let now = Instant::now();
        let quick = self.quick.get_or_insert_default();
        if quick.cpu.is_none() && self.meters.cpu.is_some() {
            // its readings so far say nothing about these
            (quick.cpu, quick.last) = (cpu_counters(false), None);
        }
        quick.read(sys, needs, Duration::from_secs(6));
        // Windows needs a moment to say anything useful about the GPU, and asking costs the most.
        if needs & need::GPU != 0 && self.gpu_t.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(450)) {
            self.sample_gpu();
            sys.gpu = self.gpu_sys.clone();
            self.video_memory(sys);
        }
        self.cpu_extras(sys, now, needs & need::TEMP != 0);
        sys.t = now_ms();
    }

    fn video_memory(&self, sys: &mut System) {
        let g = &mut sys.gpu;
        // Windows lets built-in graphics borrow up to half of the RAM.
        (g.vram, g.vram_total) = if self.card_memory > 0 { (g.dedicated, self.card_memory) } else { (g.dedicated + g.shared, sys.mem.total / 2) };
    }

    /// Fills in what the counters only give indirectly: the clock speed and the temperature.
    fn cpu_extras(&mut self, sys: &mut System, now: Instant, temp: bool) {
        sys.cpu.mhz = self.base_mhz * sys.cpu.perf / 100.0;
        // A temperature moves slowly; once a second is plenty.
        if temp && self.thermal_t.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(900)) {
            self.thermal_t = Some(now);
            if let Some(p) = self.thermal.as_mut() {
                p.collect();
                // tenths of a kelvin; the hottest zone is the one that matters
                self.temp = p.array("temp").into_iter().map(|x| x.1 / 10.0 - 273.15).filter(|c| (1.0..130.0).contains(c)).reduce(f64::max);
                if self.temp.is_none() && self.tick > self.thermal_from + 5 {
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
        for (name, v) in g.array_above("eng", 0.0) {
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
}
