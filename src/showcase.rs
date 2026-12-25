//! A made-up machine for screenshots, so that none shows a real one. Not part of the app:
//!
//!   $env:USERPROFILE = "<an empty folder>"; $env:SHOWCASE_SECS = 600
//!   cargo test showcase -- --ignored
//!
//! serves the dashboard, Settings and pictures of the popup and widget on port 7990
//! (`docs/images/README.md` has the addresses used).

use super::*;
use crate::ai::{Insight, InsightOut};

const GB: f64 = 1073741824.0;

/// Program, what it runs, its project, how many, and for all of them together: CPU %, RAM in
/// GB, I/O in MB/s, GPU %, connections.
type Row = (&'static str, &'static str, &'static str, usize, f64, f64, f64, f64, u32);
const ROWS: &[Row] = &[
    ("cargo.exe", "", "photon-engine", 1, 1.4, 0.2, 6.0, 0.0, 0),
    ("rustc.exe", "", "photon-engine", 6, 26.0, 2.6, 38.0, 0.0, 0),
    ("chrome.exe", "", "", 24, 8.6, 3.2, 2.2, 14.0, 61),
    ("node.exe", "vite", "storefront", 2, 6.2, 1.1, 4.0, 0.0, 9),
    ("node.exe", "vitest", "storefront ▸ feat/checkout", 5, 7.4, 1.7, 7.5, 0.0, 2),
    ("python.exe", "uvicorn", "payments-api", 2, 2.3, 0.5, 0.6, 0.0, 14),
    ("python.exe", "pytest", "payments-api", 3, 3.8, 0.9, 3.1, 0.0, 6),
    ("Code.exe", "", "", 14, 3.1, 1.8, 1.0, 2.2, 18),
    ("vmmemWSL.exe", "", "", 1, 2.6, 2.6, 1.4, 0.0, 0),
    ("com.docker.backend.exe", "", "", 3, 0.6, 0.4, 0.3, 0.0, 12),
    ("postgres.exe", "", "", 9, 0.9, 0.6, 2.6, 0.0, 11),
    ("slack.exe", "", "", 6, 0.7, 0.8, 0.1, 0.6, 8),
    ("Spotify.exe", "", "", 5, 0.5, 0.4, 0.1, 0.8, 5),
    ("MsMpEng.exe", "", "", 1, 2.1, 0.3, 9.0, 0.0, 0),
    ("dwm.exe", "", "", 1, 0.8, 0.2, 0.0, 5.1, 0),
    ("explorer.exe", "", "", 1, 0.3, 0.2, 0.1, 0.4, 0),
    ("svchost.exe", "", "", 78, 1.1, 1.3, 0.4, 0.0, 22),
];

/// Smooth, repeatable ups and downs around 1.
fn wave(t: f64, seed: f64) -> f64 {
    1.0 + 0.06 * (t / 37.0 + seed).sin() + 0.07 * (t / 11.0 + seed * 2.1).sin() + 0.06 * (t / 4.1 + seed * 3.7).sin() + 0.04 * (t * 1.9 + seed * 5.3).sin()
}

fn procs(t: f64) -> Vec<Proc> {
    let mut out = Vec::new();
    for (row, &(name, runs, project, count, cpu, ram, io, gpu, conns)) in ROWS.iter().enumerate() {
        let stem = crate::classify::stem(name);
        let family: Arc<str> = crate::classify::family(&stem, name).into();
        let plain = name.trim_end_matches(".exe");
        for i in 0..count {
            // the first of them does the most
            let part = 2.0 * (count - i) as f64 / (count * (count + 1)) as f64;
            let k = part * wave(t, row as f64 + i as f64 * 0.4);
            let pid = 4000 + row as u32 * 400 + i as u32 * 4;
            out.push(Proc {
                pid,
                ppid: 4,
                name: name.into(),
                label: if runs.is_empty() { plain.into() } else { format!("{plain} · {runs}").into() },
                family: family.clone(),
                app: family.clone(),
                project: (!project.is_empty()).then(|| project.into()),
                context: (!runs.is_empty()).then(|| runs.into()),
                cpu: cpu * k,
                ram: (ram * GB * part * wave(t / 9.0, row as f64)) as u64,
                private: (ram * GB * part * 1.35) as u64,
                ws: (ram * GB * part * 1.2) as u64,
                io_read: io * 1e6 * k * 0.4,
                io_write: io * 1e6 * k * 0.6,
                faults: 0.2 * k,
                gpu: gpu * k,
                handles: 240 + (600.0 * part) as u32,
                threads: 12 + (30.0 * part) as u32,
                conns: (conns as f64 * part).round() as u32,
                listen: match (runs, i) {
                    ("vite", 0) => vec![5173],
                    ("uvicorn", 0) => vec![8000],
                    _ => vec![],
                },
                started: now_ms() / 1000 - 5400,
                idle_secs: 0,
                create_time: 1,
            });
        }
    }
    out
}

fn system(t: f64, at: u64) -> System {
    let util = 66.0 * wave(t, 0.0);
    System {
        t: at,
        cpu: Cpu { util, perf: 134.0, mhz: 3420.0 * wave(t / 3.0, 5.0), temp: Some(66.0 + 6.0 * (wave(t / 6.0, 1.0) - 1.0) * 5.0), queue: 1.0, max_core: (util * 1.4).min(100.0), cores: 16 },
        mem: Mem {
            total: 32 << 30,
            avail: (12.6 * GB / wave(t / 9.0, 2.0)) as u64,
            commit: (31.2 * GB) as u64,
            commit_limit: (52.0 * GB) as u64,
            commit_peak: (35.0 * GB) as u64,
            cache: 6 << 30,
            page_reads_s: 4.0,
            pages_in_s: 9.0,
            kernel_paged: 780 << 20,
            kernel_nonpaged: 610 << 20,
        },
        disks: vec![Disk { name: "0 C:".into(), active: 12.0 * wave(t, 3.0), latency_ms: 0.4, queue: 0.1, read_bps: 31e6 * wave(t, 4.0), write_bps: 46e6 * wave(t, 6.0) }],
        volumes: vec![Volume { mount: "C:\\".into(), free: 412 << 30, total: 952 << 30 }],
        gpu: Gpu { util: 24.0 * wave(t, 7.0), engine: "3D".into(), dedicated: 3 << 30, shared: 1 << 29, vram: (3.1 * GB) as u64, vram_total: 8 << 30 },
        net: Net { rx_bps: 2.4e6 * wave(t, 8.0), tx_bps: 310e3 * wave(t, 9.0), established: 168, time_wait: 12, listening: 41 },
        counts: Counts { processes: 312, threads: 4210, handles: 148_300 },
        on_ac: true,
        battery: Some(87),
        battery_watts: Some(18.4),
        battery_left_s: Some(3300),
        drive_temp: Some(43.0),
        uptime_s: 191_000,
    }
}

fn insight() -> InsightOut {
    InsightOut {
        focus: "overall".into(),
        key: None,
        source: "auto".into(),
        at: now_ms() / 1000 - 20,
        model: String::new(),
        cost_usd: 0.0004,
        seconds: 1.6,
        insight: Insight {
            headline: "The photon-engine build is using over a quarter of the CPU".into(),
            severity: "watch".into(),
            points: vec![
                "CPU: 6 rustc processes use about 26%, plus 7% from vitest in feat/checkout".into(),
                "RAM: 19 of 32 GB in use, led by Chrome (3.2 GB) and WSL (2.6 GB)".into(),
                "Defender adds 2% while it scans the build output".into(),
            ],
            actions: vec!["Pause the vitest watcher until the build is done".into(), "Exclude the target folder from Defender scans".into()],
        },
    }
}

#[test]
#[ignore = "serves sample data for screenshots"]
fn showcase() {
    let secs = std::env::var("SHOWCASE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(300u64);
    let mut cfg = Config { port: 7990, top_n: 6, ..Default::default() };
    cfg.ai.enabled = true;
    let shared = Shared::new(cfg);
    shared.ai.remember(insight());
    let snapshot = |seq: u64, t: f64| {
        let (system, procs) = (system(t, now_ms()), procs(t));
        let (apps, projects) = (analysis::group(&procs, Mode::App), analysis::group(&procs, Mode::Project));
        let findings = vec![Finding {
            id: "defender".into(),
            level: "info",
            resource: "cpu",
            title: "Defender is scanning build output".into(),
            detail: "It scans every file a build writes. Exclude your repos and package caches (npm, pip, cargo) from real-time scanning.".into(),
            culprits: vec![],
            since: now_ms() / 1000 - 140,
        }];
        let headline = analysis::headline(&system, &apps, &findings);
        let me = SelfStats { cpu: 0.05, private: 9 << 20, ws: 21 << 20, sample_ms: 1000 };
        Snapshot { seq, system, procs: procs.into(), apps: apps.into(), projects: projects.into(), findings, headline, me }
    };
    {
        // a quarter of an hour of history
        let mut hist = shared.hist.write().unwrap();
        for s in 0..900u64 {
            let (t, at) = (s as f64, now_ms() - (900 - s) * 1000);
            let (system, procs) = (system(t, at), procs(t));
            hist.record(&system, &analysis::group(&procs, Mode::App), &analysis::group(&procs, Mode::Project), &procs);
        }
    }
    shared.publish(snapshot(1, 900.0));
    let listener = std::net::TcpListener::bind("127.0.0.1:7990").unwrap();
    let s = shared.clone();
    std::thread::spawn(move || crate::server::serve(s, listener));
    for i in 1..secs {
        std::thread::sleep(Duration::from_secs(1));
        let snap = snapshot(i + 1, 900.0 + i as f64);
        shared.hist.write().unwrap().record(&snap.system, &snap.apps, &snap.projects, &snap.procs);
        shared.publish(snap);
    }
}
