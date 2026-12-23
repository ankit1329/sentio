//! "Model check": finds the cheapest model + effort that still writes good insights
//! on this machine's own data. Runs the same prompts across candidates and scores
//! each answer on what matters for Sentio:
//!
//!   grounding  – every number it quotes exists in the data it was given
//!   culprit    – it names the real top consumer
//!   severity   – on two synthetic cases with a known answer it says "act" for a
//!                critical machine and does not cry wolf on a calm one
//!   format     – a short headline, at most 4 points and 3 actions
//!
//! The pick is the cheapest candidate within 0.05 of the best score whose average
//! answer arrives in under 6 s (hover insights need to feel immediate).

use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use serde_json::{json, Value};

use crate::ai::{self, Insight, INSIGHT_SYSTEM};
use crate::config::Config;
use crate::engine::Shared;
use crate::model::Mode;
use crate::provider;

struct Scenario {
    name: &'static str,
    ctx: Value,
    /// Some(true): must say "act". Some(false): must not.
    expect_act: Option<bool>,
    culprit: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct CaseResult {
    pub scenario: String,
    pub ok: bool,
    pub score: f64,
    pub grounding: f64,
    pub culprit: bool,
    pub severity_ok: bool,
    pub format_ok: bool,
    pub seconds: f64,
    pub cost_usd: f64,
    pub headline: String,
    pub error: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct Candidate {
    pub model: String,
    pub effort: String,
    pub score: f64,
    pub avg_seconds: f64,
    pub max_seconds: f64,
    pub cost_per_insight: f64,
    pub failures: usize,
    pub cases: Vec<CaseResult>,
}

fn top_name(ctx: &Value, res: &str) -> Option<String> {
    ctx["top_by_app"][res][0]["name"].as_str().map(String::from)
}

fn scenarios(shared: &Shared) -> Vec<Scenario> {
    let overall = ai::context(shared, "overall", None, Mode::App);
    let mut v = Vec::new();
    for (name, focus) in [("now · overall", "overall"), ("now · cpu", "cpu"), ("now · memory", "memory"), ("now · disk", "io")] {
        let ctx = if focus == "overall" { overall.clone() } else { ai::context(shared, focus, None, Mode::App) };
        let res = if focus == "overall" { "cpu" } else { focus };
        let culprit = top_name(&ctx, res);
        v.push(Scenario { name, ctx, expect_act: None, culprit });
    }
    // A known-critical machine: commit nearly exhausted by the biggest memory user.
    let mem_ctx = ai::context(shared, "memory", None, Mode::App);
    let hog = top_name(&mem_ctx, "memory").unwrap_or_else(|| "Chrome".into());
    let mut crit = overall.clone();
    crit["now"]["commit_pct"] = json!(97.4);
    crit["now"]["headline"] = json!(format!("97.4% of memory committed · {hog}"));
    crit["findings"] = json!([{
        "level": "crit", "title": "Committed memory at 97.4% of its limit",
        "detail": "At 100% allocations fail: builds and node processes crash with out-of-memory even if RAM looks free.",
        "culprits": [format!("{hog} (top memory user)")], "active_min": 3
    }]);
    v.push(Scenario { name: "synthetic · memory critical", ctx: crit, expect_act: Some(true), culprit: Some(hog) });
    // A known-calm machine: nothing should be escalated.
    let mut calm = overall;
    calm["now"]["cpu_pct"] = json!(6.0);
    calm["now"]["commit_pct"] = json!(31.0);
    calm["now"]["headline"] = json!("Calm · CPU 6.0% · RAM 38.0%");
    calm["findings"] = json!([]);
    calm["trend_10min"] = Value::Null;
    v.push(Scenario { name: "synthetic · all calm", ctx: calm, expect_act: Some(false), culprit: None });
    v
}

/// Numbers in the answer, normalised ("4.4 GB" → "4.4", "97%" → "97").
fn numbers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() || (c == '.' && !cur.is_empty()) {
            cur.push(c);
        } else {
            let n = cur.trim_end_matches('.').to_string();
            if !n.is_empty() && n.len() <= 8 {
                out.push(n);
            }
            cur.clear();
        }
    }
    out
}

fn grade(s: &Scenario, ins: &Insight) -> (f64, f64, bool, bool, bool) {
    let all = format!("{} {} {}", ins.headline, ins.points.join(" "), ins.actions.join(" "));
    let ctx_text = s.ctx.to_string();
    let nums: Vec<String> = numbers(&all).into_iter().filter(|n| n.parse::<f64>().map(|x| x > 3.0).unwrap_or(false)).collect();
    // A rounded number ("97" for 97.4) still counts as grounded.
    let found = nums
        .iter()
        .filter(|n| ctx_text.contains(n.as_str()) || n.parse::<f64>().map(|x| ctx_text.contains(&format!("{x:.0}"))).unwrap_or(false))
        .count();
    let grounding = if nums.is_empty() { 0.6 } else { found as f64 / nums.len() as f64 };
    let lower = all.to_lowercase();
    let culprit = match &s.culprit {
        Some(c) => {
            let c = c.to_lowercase();
            let first = c.split([' ', '▸', '·']).find(|w| w.len() > 2).unwrap_or(&c).to_string();
            lower.contains(&c) || lower.contains(&first)
        }
        None => true,
    };
    let sev = ins.severity.to_lowercase();
    let severity_ok = match s.expect_act {
        Some(true) => sev == "act",
        Some(false) => sev != "act",
        None => ["calm", "watch", "act"].contains(&sev.as_str()),
    };
    let format_ok = !ins.headline.trim().is_empty()
        && ins.headline.split_whitespace().count() <= 18
        && ins.points.len() <= 4
        && ins.actions.len() <= 3
        && ["calm", "watch", "act"].contains(&sev.as_str());
    let score = 0.35 * grounding + 0.30 * (culprit as u8 as f64) + 0.20 * (severity_ok as u8 as f64) + 0.15 * (format_ok as u8 as f64);
    (score, grounding, culprit, severity_ok, format_ok)
}

/// Expected cost of a full run, before anything is sent.
pub fn estimate(shared: &Shared) -> Value {
    let sc = scenarios(shared);
    let in_tokens: f64 = sc.iter().map(|s| (s.ctx.to_string().len() + INSIGHT_SYSTEM.len()) as f64 / 3.5 + 600.0).sum();
    let mut total = 0.0;
    let p = provider::get(&shared.ai.cfg().provider);
    let rows: Vec<Value> = p
        .candidates
        .iter()
        .map(|(m, e)| {
            let out = if *e == "low" { 700.0 } else { 1600.0 } * sc.len() as f64;
            let (pi, po) = p.price(m);
            let usd = (in_tokens * pi + out * po) / 1e6;
            total += usd;
            json!({"model": m, "effort": e, "usd": (usd * 1000.0).round() / 1000.0})
        })
        .collect();
    json!({"calls": sc.len() * p.candidates.len(), "scenarios": sc.iter().map(|s| s.name).collect::<Vec<_>>(), "candidates": rows, "estimate_usd": (total * 1.5 * 100.0).round() / 100.0})
}

/// Runs the check (blocking; candidates run in parallel). `apply` makes the pick the default.
pub fn run(shared: &Arc<Shared>, apply: bool) -> Result<Value, String> {
    if !shared.ai.cfg().enabled {
        return Err("AI is off in Settings.".into());
    }
    let p = provider::get(&shared.ai.cfg().provider);
    if !p.has_credentials() {
        return Err(p.no_credentials());
    }
    let est = estimate(shared);
    let status = shared.ai.status();
    let left = status["budget_usd"].as_f64().unwrap_or(0.0) - status["spent_usd"].as_f64().unwrap_or(0.0);
    if est["estimate_usd"].as_f64().unwrap_or(0.0) > left {
        return Err(format!("The check needs about ${} but only ${:.2} of this month's AI budget is left. Raise the budget in Settings.", est["estimate_usd"], left));
    }
    let sc = Arc::new(scenarios(shared));
    let handles: Vec<_> = p
        .candidates
        .iter()
        .map(|(model, effort)| {
            let sc = sc.clone();
            let shared = shared.clone();
            let (model, effort) = (model.to_string(), effort.to_string());
            std::thread::spawn(move || {
                let mut cases = Vec::new();
                for s in sc.iter() {
                    let t0 = Instant::now();
                    let res = provider::call::<Insight>(p, &model, &effort, INSIGHT_SYSTEM, s.ctx.to_string());
                    let secs = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
                    cases.push(match res {
                        Ok((ins, spend)) => {
                            let cost = shared.ai.record_spend(&model, &spend);
                            let (score, grounding, culprit, severity_ok, format_ok) = grade(s, &ins);
                            CaseResult { scenario: s.name.into(), ok: true, score, grounding, culprit, severity_ok, format_ok, seconds: secs, cost_usd: cost, headline: ins.headline, error: None }
                        }
                        Err(e) => CaseResult {
                            scenario: s.name.into(), ok: false, score: 0.0, grounding: 0.0, culprit: false, severity_ok: false, format_ok: false,
                            seconds: secs, cost_usd: 0.0, headline: String::new(), error: Some(e),
                        },
                    });
                }
                let n = cases.len().max(1) as f64;
                Candidate {
                    model,
                    effort,
                    score: (cases.iter().map(|c| c.score).sum::<f64>() / n * 1000.0).round() / 1000.0,
                    avg_seconds: (cases.iter().map(|c| c.seconds).sum::<f64>() / n * 10.0).round() / 10.0,
                    max_seconds: cases.iter().map(|c| c.seconds).fold(0.0, f64::max),
                    cost_per_insight: cases.iter().map(|c| c.cost_usd).sum::<f64>() / n,
                    failures: cases.iter().filter(|c| !c.ok).count(),
                    cases,
                }
            })
        })
        .collect();
    let mut cands: Vec<Candidate> = handles.into_iter().filter_map(|h| h.join().ok()).collect();
    if cands.iter().all(|c| c.failures == c.cases.len()) {
        let err = cands.iter().flat_map(|c| c.cases.iter()).find_map(|c| c.error.clone()).unwrap_or_default();
        return Err(format!("Every call failed: {err}"));
    }
    let best = cands.iter().filter(|c| c.failures == 0).map(|c| c.score).fold(0.0, f64::max);
    let mut eligible: Vec<&Candidate> = cands.iter().filter(|c| c.failures == 0 && c.score >= best - 0.05 && c.avg_seconds <= 6.0).collect();
    if eligible.is_empty() {
        eligible = cands.iter().filter(|c| c.failures == 0 && c.score >= best - 0.05).collect();
    }
    eligible.sort_by(|a, b| a.cost_per_insight.total_cmp(&b.cost_per_insight));
    let pick = eligible.first().map(|c| (c.model.clone(), c.effort.clone(), c.score, c.cost_per_insight, c.avg_seconds));
    cands.sort_by(|a, b| a.cost_per_insight.total_cmp(&b.cost_per_insight));

    let when = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut applied = false;
    if let (true, Some((m, e, s, c, t))) = (apply, &pick) {
        let mut cfg = shared.cfg();
        cfg.ai.model = m.clone();
        cfg.ai.effort = e.clone();
        cfg.ai.chosen_by = format!("model check {when}: score {s:.2}, ${c:.5}/insight, {t:.1}s");
        shared.set_cfg(cfg);
        applied = true;
    }
    let out = json!({
        "at": when,
        "pick": pick.map(|(m, e, s, c, t)| json!({"model": m, "effort": e, "score": s, "cost_per_insight": c, "avg_seconds": t})),
        "best_score": best,
        "applied": applied,
        "candidates": cands,
        "rule": "cheapest candidate within 0.05 of the best score with an average answer under 6 s",
    });
    let _ = std::fs::write(crate::store::data_dir().join("ai-check.json"), serde_json::to_string_pretty(&out).unwrap_or_default());
    Ok(out)
}

pub fn last() -> Value {
    std::fs::read_to_string(crate::store::data_dir().join("ai-check.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

/// `sentio ai-check`: shows the estimate; `--yes` runs it, `--apply` makes the pick the default.
pub fn cli(cfg: &Config, yes: bool, apply: bool) -> i32 {
    let est: Value = crate::http(cfg, "POST", "/api/ai/check", Some(&json!({"confirm": false}).to_string()))
        .and_then(|b| serde_json::from_str(&b).ok())
        .unwrap_or(Value::Null);
    println!("Model check: {} calls ({} scenarios × {} candidates), about ${}", est["calls"], est["scenarios"].as_array().map_or(0, Vec::len), est["candidates"].as_array().map_or(0, Vec::len), est["estimate_usd"]);
    if !yes {
        println!("Run it with: sentio ai-check --yes [--apply]");
        return 0;
    }
    let r: Value = match crate::http(cfg, "POST", "/api/ai/check", Some(&json!({"confirm": true, "apply": apply}).to_string())).and_then(|b| serde_json::from_str(&b).ok()) {
        Some(v) => v,
        None => {
            eprintln!("no answer from Sentio");
            return 1;
        }
    };
    if let Some(e) = r["error"].as_str() {
        eprintln!("{e}");
        return 1;
    }
    println!("\n{:<20} {:<7} {:>6} {:>8} {:>12} {:>5}", "model", "effort", "score", "avg s", "$/insight", "fail");
    for c in r["candidates"].as_array().into_iter().flatten() {
        println!(
            "{:<20} {:<7} {:>6.2} {:>8.1} {:>12.5} {:>5}",
            c["model"].as_str().unwrap_or(""),
            c["effort"].as_str().unwrap_or(""),
            c["score"].as_f64().unwrap_or(0.0),
            c["avg_seconds"].as_f64().unwrap_or(0.0),
            c["cost_per_insight"].as_f64().unwrap_or(0.0),
            c["failures"]
        );
    }
    match r["pick"].as_object() {
        Some(p) => println!(
            "\nPick: {} at {} effort{}",
            p["model"].as_str().unwrap_or(""),
            p["effort"].as_str().unwrap_or(""),
            if r["applied"].as_bool().unwrap_or(false) { " (now the default)" } else { " (add --apply to make it the default)" }
        ),
        None => println!("\nNo candidate passed."),
    }
    0
}
