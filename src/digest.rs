//! Local aggregation for digests. The script does the counting; Claude only
//! narrates what these numbers already say.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;

use crate::store::data_dir;

#[derive(Serialize, Default, Clone)]
pub struct GroupAgg {
    pub label: String,
    /// CPU used, in core-minutes (1 = one core busy for one minute).
    pub core_min: f64,
    pub cpu_avg: f64,
    pub cpu_peak: f64,
    pub mem_peak: u64,
    pub io_total: f64,
    pub faults_total: f64,
    pub minutes: u32,
    pub procs_peak: u64,
}

#[derive(Serialize, Default, Clone)]
pub struct SysAgg {
    pub minutes: u32,
    pub cpu_avg: f64,
    pub cpu_peak: f64,
    pub commit_avg: f64,
    pub commit_peak: f64,
    pub avail_min: f64,
    pub lat_peak: f64,
    pub gpu_avg: f64,
    /// Minutes with average CPU above 80%.
    pub cpu_busy_min: u32,
    /// Minutes with commit above 85%.
    pub mem_pressure_min: u32,
    /// Minutes with disk latency above 50 ms.
    pub disk_slow_min: u32,
}

#[derive(Serialize, Default, Clone)]
pub struct Incident {
    pub at: String,
    pub level: String,
    pub title: String,
    pub culprits: Vec<String>,
    pub minutes: Option<f64>,
    pub ongoing: bool,
}

#[derive(Serialize, Default, Clone)]
pub struct DigestData {
    pub period: String,
    pub key: String,
    pub from: String,
    pub to: String,
    pub system: SysAgg,
    pub apps: Vec<GroupAgg>,
    pub projects: Vec<GroupAgg>,
    pub incidents: Vec<Incident>,
}

fn read_lines(day: &str) -> Vec<Value> {
    let p = data_dir().join("history").join(format!("{day}.jsonl"));
    std::fs::read_to_string(p)
        .map(|s| s.lines().filter_map(|l| serde_json::from_str(l).ok()).collect())
        .unwrap_or_default()
}

/// `period` is "day" (`date` = YYYY-MM-DD, default today) or "hour" (last 60 minutes).
pub fn build(period: &str, date: Option<&str>, cores: usize) -> DigestData {
    let now = chrono::Local::now();
    let today = now.format("%Y-%m-%d").to_string();
    let (lines, key, from_t, to_t) = if period == "hour" {
        let from = now.timestamp() as u64 - 3600;
        // Just after midnight the hour spans two files.
        let earlier = (now - chrono::Duration::hours(1)).format("%Y-%m-%d").to_string();
        let mut v = read_lines(&earlier);
        if earlier != today {
            v.extend(read_lines(&today));
        }
        let v: Vec<Value> = v.into_iter().filter(|x| x["t"].as_u64().unwrap_or(0) >= from).collect();
        (v, now.format("%Y-%m-%dT%H").to_string(), from, now.timestamp() as u64)
    } else {
        let day = date.unwrap_or(&today).to_string();
        let v = read_lines(&day);
        let from = v.first().and_then(|x| x["t"].as_u64()).unwrap_or(0).saturating_sub(60);
        let to = v.last().and_then(|x| x["t"].as_u64()).unwrap_or(0);
        (v, day, from, to)
    };

    let mut d = DigestData { period: period.into(), key, ..Default::default() };
    d.from = lines.first().and_then(|x| x["m"].as_str()).unwrap_or("").to_string();
    d.to = lines.last().and_then(|x| x["m"].as_str()).unwrap_or("").to_string();

    let mut s = SysAgg { avail_min: 100.0, ..Default::default() };
    let mut apps: HashMap<String, GroupAgg> = HashMap::new();
    let mut projects: HashMap<String, GroupAgg> = HashMap::new();
    for l in &lines {
        let f = |k: &str| l[k].as_f64().unwrap_or(0.0);
        s.minutes += 1;
        s.cpu_avg += f("cpu");
        s.cpu_peak = s.cpu_peak.max(f("cpu_max"));
        s.commit_avg += f("commit");
        s.commit_peak = s.commit_peak.max(f("commit_max"));
        s.avail_min = s.avail_min.min(f("avail_min"));
        s.lat_peak = s.lat_peak.max(f("lat_max"));
        s.gpu_avg += f("gpu");
        if f("cpu") > 80.0 {
            s.cpu_busy_min += 1;
        }
        if f("commit_max") > 85.0 {
            s.mem_pressure_min += 1;
        }
        if f("lat_max") > 50.0 {
            s.disk_slow_min += 1;
        }
        for (field, map) in [("apps", &mut apps), ("projects", &mut projects)] {
            for g in l[field].as_array().into_iter().flatten() {
                let label = g["k"].as_str().unwrap_or("?").to_string();
                let a = map.entry(label.clone()).or_insert_with(|| GroupAgg { label, ..Default::default() });
                let cpu = g["cpu"].as_f64().unwrap_or(0.0);
                a.core_min += cpu * cores as f64 / 100.0;
                a.cpu_avg += cpu;
                a.cpu_peak = a.cpu_peak.max(cpu);
                a.mem_peak = a.mem_peak.max(g["mem"].as_u64().unwrap_or(0));
                a.io_total += g["io"].as_f64().unwrap_or(0.0);
                a.faults_total += g["f"].as_f64().unwrap_or(0.0);
                a.procs_peak = a.procs_peak.max(g["n"].as_u64().unwrap_or(0));
                a.minutes += 1;
            }
        }
    }
    if s.minutes > 0 {
        let n = s.minutes as f64;
        s.cpu_avg /= n;
        s.commit_avg /= n;
        s.gpu_avg /= n;
    } else {
        s.avail_min = 0.0;
    }
    d.system = s;
    let finish = |map: HashMap<String, GroupAgg>, total_min: u32| -> Vec<GroupAgg> {
        let mut v: Vec<GroupAgg> = map
            .into_values()
            .map(|mut g| {
                // Average over the whole period, not just the minutes it showed up.
                g.cpu_avg /= total_min.max(1) as f64;
                g
            })
            .collect();
        let mut keep: Vec<GroupAgg> = Vec::new();
        for sort in 0..3 {
            v.sort_by(|a, b| {
                let k = |g: &GroupAgg| match sort {
                    0 => g.core_min,
                    1 => g.mem_peak as f64,
                    _ => g.io_total,
                };
                k(b).total_cmp(&k(a))
            });
            for g in v.iter().take(8) {
                if !keep.iter().any(|k| k.label == g.label) {
                    keep.push(g.clone());
                }
            }
        }
        keep.sort_by(|a, b| b.core_min.total_cmp(&a.core_min));
        keep
    };
    d.apps = finish(apps, d.system.minutes);
    d.projects = finish(projects, d.system.minutes);

    // Incidents from the event log.
    let events = std::fs::read_to_string(data_dir().join("events.jsonl")).unwrap_or_default();
    let mut open: HashMap<String, Incident> = HashMap::new();
    let mut done: Vec<Incident> = Vec::new();
    for l in events.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        let t = v["t"].as_u64().unwrap_or(0);
        // A period with nothing recorded has no incidents either (not every incident ever).
        if lines.is_empty() || t < from_t || (to_t > 0 && t > to_t + 120) {
            continue;
        }
        let id = v["id"].as_str().unwrap_or("").to_string();
        let inc = Incident {
            at: v["d"].as_str().unwrap_or("").to_string(),
            level: v["level"].as_str().unwrap_or("").to_string(),
            title: v["title"].as_str().unwrap_or("").to_string(),
            culprits: v["culprits"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(String::from)).collect(),
            minutes: None,
            ongoing: false,
        };
        match v["ev"].as_str() {
            Some("start") => {
                open.insert(id, inc);
            }
            Some("end") => {
                let mut i = open.remove(&id).unwrap_or(inc);
                i.minutes = v["dur_s"].as_f64().map(|s| (s / 6.0).round() / 10.0);
                done.push(i);
            }
            _ => {}
        }
    }
    done.extend(open.into_values().map(|mut i| {
        i.ongoing = true;
        i
    }));
    done.sort_by(|a, b| a.at.cmp(&b.at));
    // Keep the digest readable: info-level noise last and capped.
    let rank = |l: &str| match l {
        "crit" => 0,
        "warn" => 1,
        _ => 2,
    };
    done.sort_by_key(|i| rank(&i.level));
    done.truncate(25);
    d.incidents = done;
    d
}

/// Deletes minute files older than `keep_days` and trims the event log.
pub fn housekeeping(keep_days: i64) {
    let dir = data_dir().join("history");
    let cutoff = (chrono::Local::now() - chrono::Duration::days(keep_days)).format("%Y-%m-%d").to_string();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.ends_with(".jsonl") && name[..name.len().min(10)] < *cutoff.as_str() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let ev = data_dir().join("events.jsonl");
    if let Ok(meta) = std::fs::metadata(&ev)
        && meta.len() > 2 * 1024 * 1024
            && let Ok(s) = std::fs::read_to_string(&ev) {
                let lines: Vec<&str> = s.lines().collect();
                let keep = lines[lines.len() / 2..].join("\n");
                let _ = std::fs::write(&ev, keep + "\n");
            }
}
