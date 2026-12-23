//! Every number Sentio can show at a glance. The widget, the popup's tiles and the Settings
//! page all work from this one table, so a stat reads the same everywhere.

use crate::model::{amount, pct, short, System};
use crate::paint::{load, Load};
use crate::store::SysPoint;

pub struct Stat {
    pub id: &'static str,
    /// On the widget and the popup's tiles.
    pub label: &'static str,
    /// In Settings.
    pub name: &'static str,
    pub group: &'static str,
    /// The popup's list of apps that belongs to it; empty for none.
    pub res: &'static str,
    /// Strokes on a 16×16 grid, see `Canvas::icon`.
    pub icon: &'static str,
}

const fn stat(id: &'static str, label: &'static str, name: &'static str, group: &'static str, res: &'static str, icon: &'static str) -> Stat {
    Stat { id, label, name, group, res, icon }
}

pub const ALL: &[Stat] = &[
    stat("cpu", "CPU", "CPU use", "Processor", "cpu", "R 4 4 8 8 1.5 F 6.7 6.7 2.6 2.6 M 6.2 1.6 L 6.2 4 M 9.8 1.6 L 9.8 4 M 6.2 12 L 6.2 14.4 M 9.8 12 L 9.8 14.4 M 1.6 6.2 L 4 6.2 M 1.6 9.8 L 4 9.8 M 12 6.2 L 14.4 6.2 M 12 9.8 L 14.4 9.8"),
    stat("temp", "TEMP", "CPU temperature", "Processor", "cpu", "A 8 11.7 2.9 2.9 -57 294 M 6.4 9.2 L 6.4 3.2 A 8 3.2 1.6 1.6 180 180 M 9.6 3.2 L 9.6 9.2 D 8 11.7 1.4 M 8 6 L 8 11"),
    stat("clock", "CLOCK", "Clock speed", "Processor", "cpu", "A 8 10.5 6.2 6.2 180 180 M 8 10.5 L 11 6.8 D 8 10.5 1 M 1.8 13.4 L 14.2 13.4"),
    stat("core", "CORE", "Busiest core", "Processor", "cpu", "R 2.4 2.4 11.2 11.2 2 M 8 2.4 L 8 13.6 M 2.4 8 L 13.6 8 F 9.4 3.8 2.8 2.8"),
    stat("queue", "QUEUE", "Work waiting for the CPU", "Processor", "cpu", "D 3 4 1 D 3 8 1 D 3 12 1 M 6.4 4 L 14 4 M 6.4 8 L 14 8 M 6.4 12 L 11 12"),
    stat("ram", "RAM", "RAM in use", "Memory", "memory", "R 1.4 4.2 13.2 6.6 1.2 M 4.6 6.6 L 4.6 8.4 M 8 6.6 L 8 8.4 M 11.4 6.6 L 11.4 8.4 M 4 10.8 L 4 13 M 8 10.8 L 8 13 M 12 10.8 L 12 13"),
    stat("commit", "COMMIT", "Committed memory", "Memory", "memory", "M 8 2 L 14 5 L 8 8 L 2 5 Z M 2 8.2 L 8 11.2 L 14 8.2 M 2 11.2 L 8 14.2 L 14 11.2"),
    stat("paging", "PAGING", "Paging from disk", "Memory", "faults", "M 2.6 5.4 L 13.4 5.4 L 10.8 2.8 M 13.4 10.6 L 2.6 10.6 L 5.2 13.2"),
    stat("gpu", "GPU", "GPU use", "Graphics", "gpu", "M 1.6 2.4 L 1.6 14 M 1.6 4 L 13.4 4 L 13.4 11.4 L 1.6 11.4 O 8 7.7 2.2 D 8 7.7 0.6 M 4.4 11.4 L 4.4 13.4 M 9 11.4 L 9 13.4"),
    stat("vram", "VRAM", "Video memory", "Graphics", "gpu", "R 3 3 10 10 1.5 M 5.8 6 L 8 10.4 L 10.2 6 M 1.2 6 L 3 6 M 1.2 10 L 3 10 M 13 6 L 14.8 6 M 13 10 L 14.8 10"),
    stat("read", "READ", "Disk read speed", "Disk", "io", "A 6 4 4.4 1.9 0 360 M 1.6 4 L 1.6 12 A 6 12 4.4 1.9 60 120 M 10.4 4 L 10.4 5.6 M 12.4 14 L 12.4 8 M 10 10.2 L 12.4 7.8 L 14.8 10.2"),
    stat("write", "WRITE", "Disk write speed", "Disk", "io", "A 6 4 4.4 1.9 0 360 M 1.6 4 L 1.6 12 A 6 12 4.4 1.9 60 120 M 10.4 4 L 10.4 5.6 M 12.4 7.8 L 12.4 13.8 M 10 11.6 L 12.4 14 L 14.8 11.6"),
    stat("active", "DISK", "Disk activity", "Disk", "io", "A 8 4 5.4 2 0 360 M 2.6 4 L 2.6 12 M 13.4 4 L 13.4 12 A 8 12 5.4 2 0 180 A 8 8 5.4 2 0 180"),
    stat("latency", "DELAY", "Disk response time", "Disk", "io", "O 8 9.4 5 M 8 9.4 L 8 6.4 M 6.4 1.8 L 9.6 1.8 M 8 1.8 L 8 4.4 M 12 4.6 L 13.2 5.8"),
    stat("free", "FREE", "Free disk space", "Disk", "", "O 8 8 6 M 8 2 L 8 8 L 13.2 11"),
    stat("ssd", "SSD", "Drive temperature", "Disk", "io", "R 1.6 3 7.6 10 1.4 M 4 10.4 L 6.8 10.4 M 11.4 8.9 L 11.4 4 A 12.7 4 1.3 1.3 180 180 M 14 4 L 14 8.9 A 12.7 11 2.1 2.1 -52 284 D 12.7 11 0.9"),
    stat("down", "DOWN", "Download speed", "Network", "net", "M 8 2.4 L 8 13 M 3.6 8.8 L 8 13.2 L 12.4 8.8"),
    stat("up", "UP", "Upload speed", "Network", "net", "M 8 13.6 L 8 3 M 3.6 7.2 L 8 2.8 L 12.4 7.2"),
    stat("conns", "CONN", "Open connections", "Network", "net", "O 3.8 8 1.9 O 12.2 3.8 1.9 O 12.2 12.2 1.9 M 5.6 7.1 L 10.4 4.7 M 5.6 8.9 L 10.4 11.3"),
    stat("battery", "BATT", "Battery", "Power", "", "R 1.4 4.6 11.6 6.8 1.6 M 14.8 6.8 L 14.8 9.2 F 3.2 6.4 5.2 3.2"),
    stat("power", "POWER", "Battery power, in or out", "Power", "cpu", "M 9 1.6 L 3.6 9 L 7.6 9 L 7 14.4 L 12.4 7 L 8.4 7 Z"),
    stat("left", "LEFT", "Battery time left", "Power", "", "M 4 2 L 12 2 M 4 14 L 12 14 M 5 2 L 5 4.8 L 8 8 L 11 4.8 L 11 2 M 5 14 L 5 11.2 L 8 8 L 11 11.2 L 11 14"),
    stat("top", "TOP", "Busiest app", "System", "cpu", "M 2.8 12.6 L 2 5 L 5.4 8 L 8 3 L 10.6 8 L 14 5 L 13.2 12.6 Z"),
    stat("procs", "PROC", "Processes", "System", "", "R 1.8 2.6 9 7.6 1.2 M 5 13.4 L 14.2 13.4 L 14.2 6 M 1.8 5.2 L 10.8 5.2"),
    stat("threads", "THRD", "Threads", "System", "", "M 4 2 L 4 5 L 6 8 L 4 11 L 4 14 M 8 2 L 8 5 L 10 8 L 8 11 L 8 14 M 12 2 L 12 5 L 14 8 L 12 11 L 12 14"),
    stat("handles", "HNDL", "Handles", "System", "handles", "O 5.6 8 3.6 O 10.4 8 3.6"),
    stat("uptime", "ON", "Time since restart", "System", "", "O 8 8 6 M 8 4.4 L 8 8 L 10.8 9.6"),
];

pub fn find(id: &str) -> Option<&'static Stat> {
    ALL.iter().find(|s| s.id == id)
}

/// Keeps the known stats, once each, in the order given. Names from earlier versions still work.
pub fn known(ids: &[String], or: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let now: &[&str] = match id.as_str() {
            "memory" => &["ram"],
            "disk" => &["active"],
            "net" => &["down", "up"],
            other => &[other],
        };
        for id in now {
            if find(id).is_some() && !out.iter().any(|o| o == id) {
                out.push(id.to_string());
            }
        }
    }
    if out.is_empty() { or.iter().map(|s| s.to_string()).collect() } else { out }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Value {
    pub number: String,
    pub unit: &'static str,
    /// 0..100 for a gauge; None when the stat has no natural full mark.
    pub level: Option<f32>,
    pub load: Load,
}

/// Speeds on a gauge: each factor of ten is a quarter, so small and large ones both show.
fn speed_level(bps: f64, from: f64) -> f64 {
    ((bps / from).max(1.0).log10() / 4.0 * 100.0).min(100.0)
}

fn count(v: f64, decimals: u8) -> String {
    if v < 9999.5 { format!("{v:.0}") } else { format!("{}k", short(v / 1000.0, decimals)) }
}

pub fn span(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 { format!("{d}d {h}h") } else if h > 0 { format!("{h}h {m}m") } else { format!("{m}m") }
}

/// What a stat reads now. `top` is the app using the most CPU.
pub fn value(id: &str, s: &System, top: Option<&str>, decimals: u8) -> Value {
    let percent = |v: f64, l: Load| Value { number: short(v, decimals), unit: "%", level: Some(v as f32), load: l };
    let missing = || Value { number: "–".into(), ..Default::default() };
    let plain = |number: String, unit: &'static str| Value { number, unit, ..Default::default() };
    let speed = |bps: f64, from: f64| {
        // From kilobytes up: bytes would only flicker.
        let (number, unit) = if bps < 999.5 * 1024.0 { (short(bps / 1024.0, decimals), "KB/s") } else {
            let (n, u) = amount(bps, decimals);
            (n, if u == "GB" { "GB/s" } else { "MB/s" })
        };
        Value { number, unit, level: Some(speed_level(bps, from) as f32), load: Load::Calm }
    };
    let degrees = |c: f64, l: Load| Value { number: short(c, decimals), unit: "°C", level: Some(c as f32), load: l };
    let disk = s.worst_disk();
    match id {
        "cpu" => percent(s.cpu.util, load(s.cpu.util, 50.0, 75.0, 95.0)),
        "temp" => s.cpu.temp.map_or_else(missing, |c| degrees(c, load(c, 75.0, 88.0, 97.0))),
        "clock" => Value { number: format!("{:.1}", s.cpu.mhz / 1000.0), unit: "GHz", level: Some((s.cpu.perf / 2.0) as f32), load: Load::Calm },
        "core" => percent(s.cpu.max_core, load(s.cpu.max_core, 85.0, 98.0, 101.0)),
        "queue" => {
            let full = pct(s.cpu.queue, s.cpu.cores as f64 * 2.0);
            Value { number: count(s.cpu.queue, decimals), unit: "", level: Some(full as f32), load: load(full, 25.0, 50.0, 100.0) }
        }
        "ram" => percent(s.ram_pct(), load(s.ram_pct(), 75.0, 88.0, 95.0)),
        "commit" => percent(s.commit_pct(), load(s.commit_pct(), 70.0, 85.0, 95.0)),
        "paging" => {
            let v = s.mem.page_reads_s;
            Value { number: count(v, decimals), unit: "/s", level: Some(speed_level(v, 1.0) as f32), load: load(v, 80.0, 150.0, 500.0) }
        }
        "gpu" => percent(s.gpu.util, load(s.gpu.util, 60.0, 85.0, 97.0)),
        "vram" => {
            let (number, unit) = amount(s.gpu.vram as f64, decimals);
            let full = pct(s.gpu.vram as f64, s.gpu.vram_total as f64);
            Value { number, unit, level: Some(full as f32), load: load(full, 70.0, 85.0, 95.0) }
        }
        "read" => speed(s.disks.iter().map(|d| d.read_bps).sum(), 1e5),
        "write" => speed(s.disks.iter().map(|d| d.write_bps).sum(), 1e5),
        "active" => {
            let v = s.disks.iter().map(|d| d.active).fold(0.0, f64::max);
            percent(v, load(v, 60.0, 85.0, 97.0))
        }
        "latency" => {
            let v = disk.map_or(0.0, |d| d.latency_ms);
            Value { number: short(v, decimals), unit: "ms", level: Some((v * 2.0) as f32), load: load(v, 25.0, 50.0, 200.0) }
        }
        // The drive with the least room left is the one to know about.
        "free" => match s.volumes.iter().min_by(|a, b| pct(a.free as f64, a.total as f64).total_cmp(&pct(b.free as f64, b.total as f64))) {
            Some(v) => {
                let (number, unit) = amount(v.free as f64, decimals);
                let used = 100.0 - pct(v.free as f64, v.total as f64);
                Value { number, unit, level: Some(used as f32), load: load(used, 85.0, 90.0, 97.0) }
            }
            None => missing(),
        },
        "ssd" => s.drive_temp.map_or_else(missing, |c| degrees(c, load(c, 60.0, 70.0, 80.0))),
        "down" => speed(s.net.rx_bps, 1e4),
        "up" => speed(s.net.tx_bps, 1e4),
        "conns" => plain(count(s.net.established as f64, decimals), ""),
        "battery" => s.battery.map_or_else(missing, |b| {
            let used = if s.on_ac { 0.0 } else { 100.0 - b as f64 };
            Value { number: b.to_string(), unit: if s.on_ac { "% ⚡" } else { "%" }, level: Some(b as f32), load: load(used, 70.0, 85.0, 93.0) }
        }),
        "power" => s.battery_watts.map_or_else(missing, |w| plain(short(w, decimals), "W")),
        "left" => s.battery_left_s.map_or_else(missing, |t| plain(span(t), "")),
        "top" => top.map_or_else(missing, |t| plain(t.into(), "")),
        "procs" => plain(count(s.counts.processes as f64, decimals), ""),
        "threads" => plain(count(s.counts.threads as f64, decimals), ""),
        "handles" => plain(count(s.counts.handles as f64, decimals), ""),
        "uptime" => plain(span(s.uptime_s), ""),
        _ => missing(),
    }
}

/// The widest number and unit a stat can show, so nothing moves when it changes.
pub fn widest(id: &str, decimals: u8) -> (&'static str, &'static str) {
    // One digit is as wide as another in the fonts used, and "88.8" is wider than "888".
    let number = if decimals > 0 { "88.8" } else { "888" };
    match id {
        "cpu" | "core" | "ram" | "commit" | "gpu" | "active" => (number, "%"),
        "temp" | "ssd" => (number, "°C"),
        "clock" => ("8.8", "GHz"),
        "read" | "write" | "down" | "up" => (number, "MB/s"),
        "vram" | "free" => (number, "MB"),
        "latency" => (number, "ms"),
        "battery" => ("888", "% ⚡"),
        "power" => (number, "W"),
        "paging" => ("8888", "/s"),
        "queue" | "conns" | "procs" => ("8888", ""),
        "threads" | "handles" => (if decimals > 0 { "888.8k" } else { "888k" }, ""),
        "left" | "uptime" => ("88d 88h", ""),
        "top" => ("msedgewebvie", ""),
        _ => (number, ""),
    }
}

/// A second line for the popup's large tiles.
pub fn detail(id: &str, s: &System) -> [String; 2] {
    let one = |a: String| [a, String::new()];
    let show = |id: &str| {
        let v = value(id, s, None, 1);
        format!("{} {}", v.number, v.unit)
    };
    let of = |used: u64, total: u64| {
        let (t, unit) = amount(total as f64, 1);
        format!("{:.1} / {t} {unit}", used as f64 / total.max(1) as f64 * t.parse::<f64>().unwrap_or(0.0))
    };
    match id {
        "cpu" => [if s.cpu.temp.is_some() { show("temp") } else { String::new() }, show("clock")],
        "ram" => [of(s.mem.total.saturating_sub(s.mem.avail), s.mem.total), format!("{} free", crate::model::bytes(s.mem.avail as f64))],
        "commit" => one(of(s.mem.commit, s.mem.commit_limit)),
        "gpu" => one(format!("VRAM {}", show("vram"))),
        "vram" => one(format!("of {}", crate::model::bytes(s.gpu.vram_total as f64))),
        "active" => [format!("R {}", show("read")), format!("W {}", show("write"))],
        "free" => match s.volumes.iter().min_by(|a, b| pct(a.free as f64, a.total as f64).total_cmp(&pct(b.free as f64, b.total as f64))) {
            Some(v) => one(format!("on {}", v.mount.trim_end_matches('\\'))),
            None => one(String::new()),
        },
        "battery" if s.battery.is_some() => [if s.on_ac { "plugged in".into() } else { "on battery".into() }, s.battery_left_s.map_or(String::new(), |t| format!("{} left", span(t)))],
        _ => one(String::new()),
    }
}

/// A point of a stat's history on the same 0..100 scale as its gauge; None when it is not kept.
pub fn past(id: &str, p: &SysPoint) -> Option<f32> {
    Some(match id {
        "cpu" => p.cpu,
        "temp" => p.temp,
        "clock" => p.perf / 2.0,
        "ram" => 100.0 - p.avail,
        "commit" => p.commit,
        "gpu" => p.gpu,
        "vram" => p.vram,
        "active" => p.disk,
        "latency" => p.lat * 2.0,
        "read" => speed_level(p.read as f64, 1e5) as f32,
        "write" => speed_level(p.write as f64, 1e5) as f32,
        "down" => speed_level(p.rx as f64, 1e4) as f32,
        "up" => speed_level(p.tx as f64, 1e4) as f32,
        "paging" => speed_level(p.faults as f64, 1.0) as f32,
        _ => return None,
    }
    .clamp(0.0, 100.0))
}

/// What has to be read for a set of stats, besides the CPU and memory, which always are.
pub mod need {
    pub const GPU: u8 = 1;
    pub const NET: u8 = 2;
    pub const DISK: u8 = 4;
    pub const TEMP: u8 = 8;
    /// Set whenever something is on show, even if it needs nothing else.
    pub const SHOWN: u8 = 128;
    pub const ALL: u8 = GPU | NET | DISK | TEMP | SHOWN;
}

pub fn needs(ids: &[String]) -> u8 {
    ids.iter().fold(need::SHOWN, |all, id| {
        all | match id.as_str() {
            "gpu" | "vram" => need::GPU,
            "down" | "up" => need::NET,
            "read" | "write" | "active" | "latency" => need::DISK,
            "temp" => need::TEMP,
            _ => 0,
        }
    })
}

#[cfg(test)]
pub fn sample() -> System {
    use crate::model::*;
    System {
        cpu: Cpu { util: 89.93, perf: 131.0, mhz: 3144.0, temp: Some(75.04), queue: 3.0, max_core: 100.0, cores: 16 },
        mem: Mem { total: 32 << 30, avail: 9 << 30, commit: 40 << 30, commit_limit: 80 << 30, page_reads_s: 42.0, ..Default::default() },
        disks: vec![Disk { active: 1.9, latency_ms: 0.6, read_bps: 2.6e6, write_bps: 3.1e6, ..Default::default() }],
        volumes: vec![Volume { mount: "C:\\".into(), free: 212 << 30, total: 952 << 30 }],
        gpu: Gpu { util: 3.9, vram: 1288490188, vram_total: 16 << 30, ..Default::default() },
        net: Net { rx_bps: 54e3, tx_bps: 62e3, established: 184, ..Default::default() },
        counts: Counts { processes: 412, threads: 6120, handles: 214_500 },
        battery: Some(23),
        on_ac: true,
        battery_watts: Some(14.2),
        battery_left_s: Some(9000),
        drive_temp: Some(41.0),
        uptime_s: 300_000,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_carry_units_and_stay_short() {
        let s = sample();
        let show = |id: &str, d: u8| {
            let v = value(id, &s, Some("Edge"), d);
            format!("{}{}", v.number, v.unit)
        };
        for (id, one, none) in [
            ("cpu", "89.9%", "90%"),
            ("core", "100%", "100%"),
            ("temp", "75.0°C", "75°C"),
            ("clock", "3.1GHz", "3.1GHz"),
            ("ram", "71.9%", "72%"),
            ("vram", "1.2GB", "1GB"),
            ("read", "2.5MB/s", "2MB/s"),
            ("down", "52.7KB/s", "53KB/s"),
            ("free", "212GB", "212GB"),
            ("handles", "214k", "214k"),
            ("left", "2h 30m", "2h 30m"),
            ("uptime", "3d 11h", "3d 11h"),
            ("top", "Edge", "Edge"),
        ] {
            assert_eq!((show(id, 1).as_str(), show(id, 0).as_str()), (one, none), "{id}");
        }
        assert_eq!(value("temp", &System::default(), None, 1).number, "–");
        assert_eq!(detail("ram", &s)[0], "23.0 / 32.0 GB");
    }

    #[test]
    fn old_choices_still_work() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(known(&ids(&["cpu", "memory", "disk", "net", "fan", "cpu"]), &[]), ["cpu", "ram", "active", "down", "up"]);
        assert_eq!(known(&ids(&["fan"]), &["cpu"]), ["cpu"]);
    }

    #[test]
    fn every_stat_is_complete() {
        for (i, s) in ALL.iter().enumerate() {
            assert!(ALL[..i].iter().all(|o| o.id != s.id && o.label != s.label && o.icon != s.icon), "{}", s.id);
            assert!(s.res.is_empty() || crate::model::Res::parse(s.res).is_some(), "{}", s.id);
            assert_ne!(value(s.id, &sample(), Some("Edge"), 1).number, "–", "{}", s.id);
        }
    }
}
