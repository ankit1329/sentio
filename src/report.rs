//! Plain-text rendering of a view, for `sentio top` and GET /api/top.
//! Short enough that a coding agent can read it before spawning more work.

use serde_json::Value;

use crate::model::{bytes, short, Res};

pub fn text(v: &Value) -> String {
    let mut o = String::new();
    let sys = &v["system"];
    let f = |x: &Value| x.as_f64().unwrap_or(0.0);
    let state = v["headline"]["state"].as_str().unwrap_or("?").to_uppercase();
    o.push_str(&format!("{state}  {}\n", v["headline"]["text"].as_str().unwrap_or("")));

    let commit = f(&sys["mem"]["commit"]);
    let limit = f(&sys["mem"]["commit_limit"]).max(1.0);
    let avail = f(&sys["mem"]["avail"]);
    let disk = sys["disks"].as_array().and_then(|d| {
        d.iter().max_by(|a, b| f(&a["latency_ms"]).total_cmp(&f(&b["latency_ms"])))
    });
    o.push_str(&format!(
        "cpu {}% ({:.1} GHz{}, queue {:.0}, {} cores) · ram {}% ({} free) · committed {} of {} ({}%) · paging {:.0}/s\n",
        short(f(&sys["cpu"]["util"]), 1),
        f(&sys["cpu"]["mhz"]) / 1000.0,
        sys["cpu"]["temp"].as_f64().map_or(String::new(), |c| format!(", {c:.1} °C")),
        f(&sys["cpu"]["queue"]),
        sys["cpu"]["cores"],
        short(100.0 - avail / f(&sys["mem"]["total"]).max(1.0) * 100.0, 1),
        bytes(avail),
        bytes(commit),
        bytes(limit),
        short(commit / limit * 100.0, 1),
        f(&sys["mem"]["page_reads_s"]),
    ));
    if let Some(d) = disk {
        o.push_str(&format!(
            "disk {} {}% active, {} ms, read {}/s, write {}/s · gpu {}%, vram {} · net ↓{}/s ↑{}/s · tcp {} (time_wait {})\n",
            d["name"].as_str().unwrap_or(""),
            short(f(&d["active"]), 1),
            short(f(&d["latency_ms"]), 1),
            bytes(f(&d["read_bps"])),
            bytes(f(&d["write_bps"])),
            short(f(&sys["gpu"]["util"]), 1),
            bytes(f(&sys["gpu"]["vram"])),
            bytes(f(&sys["net"]["rx_bps"])),
            bytes(f(&sys["net"]["tx_bps"])),
            sys["net"]["established"],
            sys["net"]["time_wait"],
        ));
    }
    for vol in sys["volumes"].as_array().into_iter().flatten() {
        let free = f(&vol["free"]);
        let total = f(&vol["total"]).max(1.0);
        if free / total < 0.15 {
            o.push_str(&format!("{} {} free ({:.0}%)\n", vol["mount"].as_str().unwrap_or(""), bytes(free), free / total * 100.0));
        }
    }

    if let Some(fs) = v["findings"].as_array().filter(|a| !a.is_empty()) {
        o.push('\n');
        for fi in fs {
            let mark = match fi["level"].as_str() {
                Some("crit") => "!!",
                Some("warn") => "! ",
                _ => "i ",
            };
            o.push_str(&format!("{mark} {}", fi["title"].as_str().unwrap_or("")));
            if let Some(c) = fi["culprits"].as_array().filter(|c| !c.is_empty()) {
                let names: Vec<&str> = c.iter().filter_map(|x| x.as_str()).collect();
                o.push_str(&format!("  ← {}", names.join(", ")));
            }
            o.push('\n');
        }
    }

    let mode = v["mode"].as_str().unwrap_or("app");
    for r in [Res::Cpu, Res::Memory, Res::Io, Res::Gpu, Res::Faults, Res::Net] {
        let items = v["tops"][r.key()].as_array().cloned().unwrap_or_default();
        if items.is_empty() {
            continue;
        }
        o.push_str(&format!("\n{} — top by {mode}\n", r.title()));
        for it in items {
            let count = it["count"].as_u64().unwrap_or(1);
            let n = if count > 1 { format!(" ×{count}") } else { String::new() };
            o.push_str(&format!(
                "  {:>10}  {:>4.0}%  {}{}\n",
                it["display"].as_str().unwrap_or(""),
                f(&it["share"]) * 100.0,
                it["label"].as_str().unwrap_or(""),
                n
            ));
        }
    }
    let me = &v["me"];
    o.push_str(&format!(
        "\nSentio itself: {:.2}% cpu, {} private, sampling every {} ms\n",
        f(&me["cpu"]),
        bytes(f(&me["private"])),
        me["sample_ms"]
    ));
    o
}
