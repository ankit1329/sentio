//! Shapes that leave the collector: what the API, CLI, history and AI all read.

use std::sync::Arc;

use serde::Serialize;

#[derive(Serialize, Clone, Default, Debug)]
pub struct Cpu {
    /// % of machine capacity (matches Task Manager's "Utility").
    pub util: f64,
    /// Current clock as % of base. Well under 100 under load = throttling.
    pub perf: f64,
    /// Current clock speed in MHz, averaged over all cores.
    pub mhz: f64,
    /// Degrees Celsius from Windows' own sensor, on machines that have one.
    pub temp: Option<f64>,
    pub queue: f64,
    pub max_core: f64,
    pub cores: usize,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Mem {
    pub total: u64,
    pub avail: u64,
    pub commit: u64,
    pub commit_limit: u64,
    pub commit_peak: u64,
    pub cache: u64,
    pub kernel_paged: u64,
    pub kernel_nonpaged: u64,
    /// Hard-fault read operations per second: the thrashing signal.
    pub page_reads_s: f64,
    pub pages_in_s: f64,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Disk {
    pub name: String,
    pub active: f64,
    pub latency_ms: f64,
    pub queue: f64,
    pub read_bps: f64,
    pub write_bps: f64,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Volume {
    pub mount: String,
    pub free: u64,
    pub total: u64,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Gpu {
    pub util: f64,
    pub engine: String,
    pub dedicated: u64,
    pub shared: u64,
    /// Video memory in use and there is: the card's own, or for graphics built into the
    /// processor the RAM it borrows.
    pub vram: u64,
    pub vram_total: u64,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Net {
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub established: u32,
    pub time_wait: u32,
    pub listening: u32,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Counts {
    pub processes: u32,
    pub threads: u32,
    pub handles: u32,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct System {
    /// Unix milliseconds.
    pub t: u64,
    pub cpu: Cpu,
    pub mem: Mem,
    pub disks: Vec<Disk>,
    pub volumes: Vec<Volume>,
    pub gpu: Gpu,
    pub net: Net,
    pub counts: Counts,
    pub on_ac: bool,
    pub battery: Option<u8>,
    /// What the battery is giving or, plugged in, taking.
    pub battery_watts: Option<f64>,
    pub battery_left_s: Option<u64>,
    /// The hottest drive, in degrees Celsius; read only while something shows it.
    pub drive_temp: Option<f64>,
    pub uptime_s: u64,
}

impl System {
    pub fn commit_pct(&self) -> f64 {
        pct(self.mem.commit as f64, self.mem.commit_limit as f64)
    }
    pub fn avail_pct(&self) -> f64 {
        pct(self.mem.avail as f64, self.mem.total as f64)
    }
    /// RAM in use, as Task Manager shows it.
    pub fn ram_pct(&self) -> f64 {
        100.0 - self.avail_pct()
    }
    pub fn worst_disk(&self) -> Option<&Disk> {
        self.disks.iter().max_by(|a, b| disk_score(a).total_cmp(&disk_score(b)))
    }
}

pub fn disk_score(d: &Disk) -> f64 {
    d.active.max((d.latency_ms * 2.0).min(100.0))
}

#[derive(Serialize, Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    // Shared with the samples before and after: a process keeps its names.
    pub name: Arc<str>,
    /// name, plus what it runs when known: "node · vite".
    pub label: Arc<str>,
    pub family: Arc<str>,
    /// Family it is charged to in app grouping (helpers charge their parent).
    pub app: Arc<str>,
    pub project: Option<Arc<str>>,
    pub context: Option<Arc<str>>,
    /// % of whole machine.
    pub cpu: f64,
    /// RAM only this process uses: Task Manager's "Memory".
    pub ram: u64,
    /// Committed memory, in RAM or not.
    pub private: u64,
    pub ws: u64,
    pub io_read: f64,
    pub io_write: f64,
    pub faults: f64,
    pub gpu: f64,
    pub handles: u32,
    pub threads: u32,
    pub conns: u32,
    pub listen: Vec<u16>,
    /// Unix seconds.
    pub started: u64,
    /// Seconds since this process last used measurable CPU.
    pub idle_secs: u64,
    #[serde(skip)]
    pub create_time: i64,
}

impl Proc {
    pub fn io(&self) -> f64 {
        self.io_read + self.io_write
    }
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Res {
    Cpu,
    Memory,
    Io,
    Gpu,
    Faults,
    Handles,
    Net,
    /// Committed memory. Not a list of its own; it names who fills the commit limit.
    Commit,
}

impl Res {
    pub const ALL: [Res; 7] = [Res::Cpu, Res::Memory, Res::Io, Res::Gpu, Res::Faults, Res::Handles, Res::Net];

    pub fn key(self) -> &'static str {
        match self {
            Res::Cpu => "cpu",
            Res::Memory => "memory",
            Res::Io => "io",
            Res::Gpu => "gpu",
            Res::Faults => "faults",
            Res::Handles => "handles",
            Res::Net => "net",
            Res::Commit => "commit",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Res::Cpu => "CPU",
            Res::Memory => "RAM",
            Res::Io => "Disk & file I/O",
            Res::Gpu => "GPU",
            Res::Faults => "Hard page faults",
            Res::Handles => "Handles",
            Res::Net => "TCP connections",
            Res::Commit => "Committed memory",
        }
    }
    pub fn parse(s: &str) -> Option<Res> {
        Res::ALL.into_iter().find(|r| r.key() == s || (s == "mem" && *r == Res::Memory))
    }
    pub fn of_proc(self, p: &Proc) -> f64 {
        match self {
            Res::Cpu => p.cpu,
            Res::Memory => p.ram as f64,
            Res::Commit => p.private as f64,
            Res::Io => p.io(),
            Res::Gpu => p.gpu,
            Res::Faults => p.faults,
            Res::Handles => p.handles as f64,
            Res::Net => p.conns as f64,
        }
    }
    pub fn of_group(self, g: &Group) -> f64 {
        match self {
            Res::Cpu => g.cpu,
            Res::Memory => g.ram as f64,
            Res::Commit => g.private as f64,
            Res::Io => g.io,
            Res::Gpu => g.gpu,
            Res::Faults => g.faults,
            Res::Handles => g.handles as f64,
            Res::Net => g.conns as f64,
        }
    }
    pub fn fmt(self, v: f64) -> String {
        match self {
            Res::Cpu | Res::Gpu => format!("{v:.1}%"),
            Res::Memory | Res::Commit => bytes(v),
            Res::Io => format!("{}/s", bytes(v)),
            Res::Faults => format!("{v:.0}/s"),
            Res::Handles | Res::Net => format!("{v:.0}"),
        }
    }
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    App,
    Project,
    Process,
}

impl Mode {
    pub fn parse(s: &str) -> Mode {
        match s {
            "project" | "projects" => Mode::Project,
            "process" | "processes" | "proc" => Mode::Process,
            _ => Mode::App,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Mode::App => "app",
            Mode::Project => "project",
            Mode::Process => "process",
        }
    }
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Group {
    pub key: String,
    pub label: String,
    /// "app", "project" or "process"
    pub kind: &'static str,
    pub count: usize,
    pub cpu: f64,
    pub ram: u64,
    pub private: u64,
    pub ws: u64,
    pub io: f64,
    pub gpu: f64,
    pub faults: f64,
    pub handles: u64,
    pub threads: u64,
    pub conns: u64,
    pub listen: Vec<u16>,
    #[serde(skip)]
    pub pids: Vec<u32>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Member {
    pub pid: u32,
    pub label: String,
    pub value: f64,
}

#[derive(Serialize, Clone, Debug)]
pub struct TopItem {
    pub key: String,
    pub label: String,
    pub kind: &'static str,
    pub count: usize,
    pub value: f64,
    /// 0..1 of the relevant total (machine CPU, RAM, all I/O...).
    pub share: f64,
    pub display: String,
    pub members: Vec<Member>,
    pub spark: Vec<f32>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Finding {
    pub id: String,
    /// "info", "warn" or "crit"
    pub level: &'static str,
    pub resource: &'static str,
    pub title: String,
    pub detail: String,
    pub culprits: Vec<String>,
    /// Unix seconds when it became active.
    pub since: u64,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Scores {
    pub cpu: f64,
    pub memory: f64,
    pub disk: f64,
    pub gpu: f64,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Headline {
    /// "calm", "busy", "strained" or "critical"
    pub state: &'static str,
    pub resource: Option<&'static str>,
    pub text: String,
    pub scores: Scores,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct SelfStats {
    pub cpu: f64,
    pub private: u64,
    pub ws: u64,
    pub sample_ms: u64,
}

pub fn pct(a: f64, b: f64) -> f64 {
    if b <= 0.0 { 0.0 } else { a / b * 100.0 }
}

pub fn bytes(v: f64) -> String {
    let (n, unit) = amount(v, 1);
    format!("{n} {unit}")
}

/// One decimal (or none), and none once there are three digits before it.
pub fn short(v: f64, decimals: u8) -> String {
    if decimals == 0 || v.abs() >= 99.95 { format!("{v:.0}") } else { format!("{v:.1}") }
}

/// A number of bytes and its unit: never more than three digits.
pub fn amount(v: f64, decimals: u8) -> (String, &'static str) {
    let (mut v, mut unit) = (v, 0);
    while v.abs() >= 999.5 && unit < 4 {
        v /= 1024.0;
        unit += 1;
    }
    (short(v, if unit == 0 { 0 } else { decimals }), ["B", "KB", "MB", "GB", "TB"][unit])
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}
