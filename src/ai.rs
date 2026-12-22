//! Claude-written insights and digests. Calls run on one worker thread with a
//! throwaway async runtime, so an idle monitor carries no network stack at all.
//! Every call is checked against a monthly budget before it is sent.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anthropic::types::beta::messages::{
    BetaEffortLevel, BetaFallbacksParam, BetaJsonOutputFormat, BetaMessageParam, BetaOutputConfig,
    MessageCreateParams,
};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::analysis;
use crate::config::{price, AiConfig};
use crate::digest::{self, DigestData};
use crate::engine::Shared;
use crate::model::*;
use crate::store::data_dir;

pub(crate) const INSIGHT_SYSTEM: &str = "You are the insight engine inside Sentio, a lightweight resource monitor on a Windows developer workstation. \
The developer runs many things in parallel: AI coding sessions, builds, test runners, dev servers, Docker/WSL and browsers. \
You receive a JSON snapshot: system vitals, active findings, the top consumers per resource grouped by app family and by project (git repo or worktree), and 10-minute trends. \
Write for someone glancing for five seconds. Name the culprit and its number. Say why it matters only when that is not obvious. \
Actions must be concrete and safe: close, stop or limit something specific, or change one setting; never suggest reinstalling or rebooting unless memory or handles are exhausted. \
Use only processes, projects and numbers present in the data; do not guess at causes the data does not show. \
If nothing needs attention, say so in the headline and give at most one point. \
severity is calm when nothing needs attention, watch when something is trending badly, act when the developer should do something now. \
'memory' values are private commit (what counts toward the commit limit); 'faults' are hard page faults per second; 'io' is file and device I/O.";

const DIGEST_SYSTEM: &str = "You write the resource digest for Sentio, a monitor on a Windows developer workstation running parallel AI coding sessions, builds, dev servers and browsers. \
You receive per-minute aggregates for a period: system averages and peaks, minutes under CPU, memory and disk pressure, the heaviest apps and projects (core_min = CPU core-minutes used, mem_peak in bytes, io_total in bytes), and the incidents that fired. \
Tell the developer what ate the machine and when it hurt, in plain words, with numbers from the data. \
Group related consumers (for example a project's node, cargo and browser processes) when the data supports it. \
Suggestions must follow from the data: a specific limit, exclusion, cap or habit. Use only names and numbers present in the data.";

pub(crate) const NO_CREDENTIALS: &str = "No Claude credentials yet. Paste an API key in Settings, or run `ant auth login` and restart Sentio.";

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct Insight {
    /// One sentence, at most 14 words: the single most important thing right now.
    pub headline: String,
    /// One of: calm, watch, act.
    pub severity: String,
    /// Zero to four short findings, each naming the resource, the culprit and its number.
    pub points: Vec<String>,
    /// Zero to three concrete, safe actions, most useful first.
    pub actions: Vec<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct Narrative {
    /// One sentence, at most 16 words, summing up the period.
    pub headline: String,
    /// Two or three sentences: how the machine was used and when it was under pressure.
    pub summary: String,
    /// Up to five lines, heaviest first: who used what, with numbers.
    pub hogs: Vec<String>,
    /// Up to four lines on the incidents that mattered, with times. Empty if none.
    pub incidents: Vec<String>,
    /// Up to three suggestions that follow from the data.
    pub suggestions: Vec<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct InsightOut {
    pub focus: String,
    pub key: Option<String>,
    pub source: String,
    pub at: u64,
    pub model: String,
    pub cost_usd: f64,
    pub seconds: f64,
    pub insight: Insight,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Usage {
    pub month: String,
    pub usd: f64,
    pub calls: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

pub(crate) struct Spend {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

enum Job {
    Insight { ctx: String, focus: String, key: Option<String>, source: String, reply: Option<Sender<Result<InsightOut, String>>> },
    Digest { data: DigestData, reply: Option<Sender<Result<Value, String>>> },
}

pub struct Ai {
    cfg: Arc<RwLock<AiConfig>>,
    tx: Mutex<Sender<Job>>,
    usage: Arc<Mutex<Usage>>,
    cache: Arc<Mutex<HashMap<String, (Instant, InsightOut)>>>,
    recent: Arc<Mutex<VecDeque<InsightOut>>>,
    auto_last: Mutex<HashMap<String, Instant>>,
    last_error: Arc<Mutex<Option<String>>>,
}

/// The SDK builds a client even with no credential, so look for one the way it would:
/// an API key or token in the environment, or a login saved by `ant auth login`.
/// A key saved for Sentio only (Settings › AI), in Windows Credential Manager so it is
/// encrypted for this Windows user, and kept out of the environment so Claude Code
/// does not pick it up. Read at most every 15 s.
const CRED_TARGET: &str = "Sentio/Anthropic API key";
static KEY_CACHE: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);

pub(crate) fn stored_key() -> Option<String> {
    let mut c = KEY_CACHE.lock().unwrap();
    if let Some((t, k)) = c.as_ref()
        && t.elapsed() < Duration::from_secs(15) {
            return k.clone();
        }
    let k = crate::win::cred_read(CRED_TARGET).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    *c = Some((Instant::now(), k.clone()));
    k
}

/// Saves (or, with an empty key, removes) the Sentio-only API key.
pub fn set_key(key: &str) -> Result<(), String> {
    let key = key.trim();
    *KEY_CACHE.lock().unwrap() = None;
    if key.is_empty() {
        crate::win::cred_delete(CRED_TARGET);
        return Ok(());
    }
    if !key.starts_with("sk-ant-") || key.len() < 24 || key.chars().any(char::is_whitespace) {
        return Err("That does not look like an Anthropic API key (they start with sk-ant-).".into());
    }
    if crate::win::cred_write(CRED_TARGET, "anthropic", key) {
        Ok(())
    } else {
        Err("Windows Credential Manager refused to save the key.".into())
    }
}

/// `…abcd` for a saved key, so the page can show which one is in use.
pub fn key_hint() -> Option<String> {
    stored_key().map(|k| format!("…{}", &k[k.len().saturating_sub(4)..]))
}
pub(crate) fn has_credentials() -> bool {
    if stored_key().is_some() {
        return true;
    }
    let env = |k: &str| std::env::var(k).map(|v| !v.trim().is_empty()).unwrap_or(false);
    if env("ANTHROPIC_API_KEY") || env("ANTHROPIC_AUTH_TOKEN") || env("ANTHROPIC_IDENTITY_TOKEN_FILE") || env("ANTHROPIC_IDENTITY_TOKEN") {
        return true;
    }
    let home = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default();
    let dir = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".config")).join("anthropic");
    std::fs::read_dir(dir).map(|mut d| d.next().is_some()).unwrap_or(false)
}

fn month() -> String {
    chrono::Local::now().format("%Y-%m").to_string()
}

/// Adds one call's cost to this month's usage and persists it. Returns the cost in USD.
fn record(usage: &Mutex<Usage>, model: &str, spend: &Spend) -> f64 {
    let (pin, pout) = price(model);
    let cost = (spend.input as f64 * pin + spend.output as f64 * pout + spend.cache_write as f64 * pin * 1.25 + spend.cache_read as f64 * pin * 0.1) / 1e6;
    let mut u = usage.lock().unwrap();
    if u.month != month() {
        *u = Usage { month: month(), ..Default::default() };
    }
    u.usd += cost;
    u.calls += 1;
    u.input_tokens += spend.input + spend.cache_read + spend.cache_write;
    u.output_tokens += spend.output;
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(data_dir().join("usage.json"), serde_json::to_string_pretty(&*u).unwrap_or_default());
    cost
}

impl Ai {
    pub fn new(cfg: AiConfig) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let usage_path = data_dir().join("usage.json");
        let usage: Usage = std::fs::read_to_string(&usage_path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let ai = Ai {
            cfg: Arc::new(RwLock::new(cfg)),
            tx: Mutex::new(tx),
            usage: Arc::new(Mutex::new(usage)),
            cache: Arc::new(Mutex::new(HashMap::new())),
            recent: Arc::new(Mutex::new(VecDeque::new())),
            auto_last: Mutex::new(HashMap::new()),
            last_error: Arc::new(Mutex::new(None)),
        };
        let (cfg, usage, recent, last_error) = (ai.cfg.clone(), ai.usage.clone(), ai.recent.clone(), ai.last_error.clone());
        std::thread::Builder::new()
            .name("ai".into())
            .stack_size(4 * 1024 * 1024)
            .spawn(move || worker(cfg, rx, usage, recent, last_error))
            .expect("spawn ai worker");
        ai
    }

    pub fn cfg(&self) -> AiConfig {
        self.cfg.read().unwrap().clone()
    }

    /// Applies new AI settings live; cached answers from another model are dropped.
    pub fn set_cfg(&self, c: AiConfig) {
        let changed = { let old = self.cfg.read().unwrap(); old.model != c.model || old.effort != c.effort };
        *self.cfg.write().unwrap() = c;
        if changed {
            self.cache.lock().unwrap().clear();
        }
    }

    pub fn record_spend(&self, model: &str, spend: &Spend) -> f64 {
        record(&self.usage, model, spend)
    }

    pub fn status(&self) -> Value {
        let c = self.cfg();
        let u = self.usage.lock().unwrap().clone();
        let spent = if u.month == month() { u.usd } else { 0.0 };
        json!({
            "enabled": c.enabled,
            "model": c.model,
            "effort": c.effort,
            "chosen_by": c.chosen_by,
            "hover_insights": c.hover_insights,
            "hover_delay_ms": c.hover_delay_ms,
            "budget_usd": c.monthly_budget_usd,
            "spent_usd": (spent * 10000.0).round() / 10000.0,
            "calls": if u.month == month() { u.calls } else { 0 },
            "credentials": has_credentials(),
            "key_hint": key_hint(),
            "last_error": self.last_error.lock().unwrap().clone(),
            "latest": self.recent.lock().unwrap().back().cloned(),
        })
    }

    pub fn recent(&self) -> Vec<InsightOut> {
        self.recent.lock().unwrap().iter().rev().cloned().collect()
    }

    pub fn check(&self) -> Result<(), String> {
        let c = self.cfg();
        if !c.enabled {
            return Err("AI insights are off. Turn them on in Settings.".into());
        }
        if !has_credentials() {
            return Err(NO_CREDENTIALS.into());
        }
        let u = self.usage.lock().unwrap();
        if u.month == month() && u.usd >= c.monthly_budget_usd {
            return Err(format!(
                "Monthly AI budget reached (${:.2} of ${:.2}). Raise it in Settings.",
                u.usd, c.monthly_budget_usd
            ));
        }
        Ok(())
    }

    /// A fresh insight for `focus` ("overall" or a resource key), optionally about one group.
    /// Repeats within `cache_secs` reuse the last answer unless `force`, so hover stays cheap.
    pub fn insight(&self, shared: &Shared, focus: &str, key: Option<String>, mode: Mode, source: &str, force: bool) -> Result<InsightOut, String> {
        let cache_key = format!("{focus}|{}|{}", key.clone().unwrap_or_default(), mode.key());
        if !force {
            let secs = self.cfg().cache_secs;
            if let Some((t, v)) = self.cache.lock().unwrap().get(&cache_key)
                && t.elapsed() < Duration::from_secs(secs) {
                    let mut v = v.clone();
                    v.source = "cache".into();
                    return Ok(v);
                }
        }
        self.check()?;
        let ctx = context(shared, focus, key.as_deref(), mode).to_string();
        let (rtx, rrx) = mpsc::channel();
        self.tx
            .lock()
            .unwrap()
            .send(Job::Insight { ctx, focus: focus.into(), key, source: source.into(), reply: Some(rtx) })
            .map_err(|_| "AI worker stopped".to_string())?;
        let out = rrx.recv_timeout(Duration::from_secs(120)).map_err(|_| "Timed out waiting for Claude".to_string())??;
        self.cache.lock().unwrap().insert(cache_key, (Instant::now(), out.clone()));
        Ok(out)
    }

    /// Fire-and-forget insight when a critical finding starts; at most once per rule per hour.
    pub fn auto_insight(&self, shared: &Shared, f: &Finding) {
        if !self.cfg().auto_anomaly || self.check().is_err() {
            return;
        }
        let rule = f.id.split(':').next().unwrap_or(&f.id).to_string();
        {
            let mut last = self.auto_last.lock().unwrap();
            if last.get(&rule).map(|t| t.elapsed() < Duration::from_secs(3600)).unwrap_or(false) {
                return;
            }
            last.insert(rule, Instant::now());
        }
        let ctx = context(shared, f.resource, None, Mode::App).to_string();
        let _ = self.tx.lock().unwrap().send(Job::Insight {
            ctx,
            focus: f.resource.into(),
            key: None,
            source: "auto".into(),
            reply: None,
        });
    }

    pub fn digest(&self, shared: &Shared, period: &str, date: Option<&str>, generate: bool) -> Result<Value, String> {
        let data = digest::build(period, date, shared.current().system.cpu.cores.max(1));
        let path = data_dir().join("digests").join(format!("{}-{}.json", data.period, data.key.replace(':', "-")));
        let cached: Option<Value> = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok());
        if !generate {
            return Ok(json!({ "data": data, "narrative": cached }));
        }
        if data.system.minutes < 5 {
            return Err("Not enough history yet: digests need at least 5 minutes of data.".into());
        }
        self.check()?;
        let (rtx, rrx) = mpsc::channel();
        self.tx.lock().unwrap().send(Job::Digest { data: data.clone(), reply: Some(rtx) }).map_err(|_| "AI worker stopped".to_string())?;
        let narrative = rrx.recv_timeout(Duration::from_secs(180)).map_err(|_| "Timed out waiting for Claude".to_string())??;
        Ok(json!({ "data": data, "narrative": narrative }))
    }

    pub fn digest_in_background(&self, shared: &Shared, period: &str) {
        if self.check().is_err() {
            return;
        }
        let data = digest::build(period, None, shared.current().system.cpu.cores.max(1));
        if data.system.minutes >= 5 {
            let _ = self.tx.lock().unwrap().send(Job::Digest { data, reply: None });
        }
    }
}

fn worker(
    cfg: Arc<RwLock<AiConfig>>,
    rx: Receiver<Job>,
    usage: Arc<Mutex<Usage>>,
    recent: Arc<Mutex<VecDeque<InsightOut>>>,
    last_error: Arc<Mutex<Option<String>>>,
) {
    while let Ok(job) = rx.recv() {
        let c = cfg.read().unwrap().clone();
        let t0 = Instant::now();
        match job {
            Job::Insight { ctx, focus, key, source, reply } => {
                let res = call::<Insight>(&c.model, &c.effort, INSIGHT_SYSTEM, ctx).map(|(insight, spend)| {
                    let cost = record(&usage, &c.model, &spend);
                    InsightOut {
                        focus,
                        key,
                        source,
                        at: now_ms() / 1000,
                        model: c.model.clone(),
                        cost_usd: (cost * 10000.0).round() / 10000.0,
                        seconds: (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0,
                        insight,
                    }
                });
                match &res {
                    Ok(out) => {
                        *last_error.lock().unwrap() = None;
                        let mut r = recent.lock().unwrap();
                        if r.len() == 30 {
                            r.pop_front();
                        }
                        r.push_back(out.clone());
                    }
                    Err(e) => *last_error.lock().unwrap() = Some(e.clone()),
                }
                if let Some(tx) = reply {
                    let _ = tx.send(res);
                }
            }
            Job::Digest { data, reply } => {
                let input = serde_json::to_string(&data).unwrap_or_default();
                let res = call::<Narrative>(&c.model, &c.effort, DIGEST_SYSTEM, input).map(|(n, spend)| {
                    let cost = record(&usage, &c.model, &spend);
                    let v = json!({
                        "narrative": n, "model": c.model, "cost_usd": (cost * 10000.0).round() / 10000.0,
                        "at": now_ms() / 1000, "period": data.period, "key": data.key,
                    });
                    let dir = data_dir().join("digests");
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(
                        dir.join(format!("{}-{}.json", data.period, data.key.replace(':', "-"))),
                        serde_json::to_string_pretty(&v).unwrap_or_default(),
                    );
                    v
                });
                if let Err(e) = &res {
                    *last_error.lock().unwrap() = Some(e.clone());
                }
                if let Some(tx) = reply {
                    let _ = tx.send(res);
                }
            }
        }
    }
}

pub(crate) fn call<T: DeserializeOwned + JsonSchema>(model: &str, effort: &str, system: &str, user: String) -> Result<(T, Spend), String> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async move {
        // The Sentio-only key wins; otherwise whatever the SDK finds (env, `ant auth login`).
        let client = match stored_key() {
            Some(k) => anthropic::Client::new(k),
            None => anthropic::Client::from_env(),
        }
        .map_err(|e| format!("No Claude credentials ({e}). Add an API key in Settings › AI, or run `ant auth login`."))?;
        let effort = match effort {
            "high" => BetaEffortLevel::High,
            "medium" => BetaEffortLevel::Medium,
            _ => BetaEffortLevel::Low,
        };
        let mut params = MessageCreateParams::new(model, [BetaMessageParam::user(user)], 8000)
            .system(system)
            .output_config(BetaOutputConfig::new().effort(effort).format(BetaJsonOutputFormat::for_type::<T>()));
        // Haiku has no server-side fallback; the other models do.
        if !model.starts_with("claude-haiku") {
            params = params.add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
        }
        let msg = client.beta().messages().create(params).await.map_err(|e| {
            let text = format!("Claude API error: {e}");
            if text.contains("401") || text.contains("authentication") {
                format!("Claude rejected the credentials. Check the API key in Settings. ({e})")
            } else {
                text
            }
        })?;
        let u = &msg.usage;
        let spend = Spend {
            input: u.input_tokens as u64,
            output: u.output_tokens as u64,
            cache_read: u.cache_read_input_tokens.unwrap_or(0) as u64,
            cache_write: u.cache_creation_input_tokens.unwrap_or(0) as u64,
        };
        let parsed = msg.parse_output::<T>().map_err(|e| format!("Claude gave no usable answer: {e}"))?;
        Ok((parsed, spend))
    })
}

/// The compact JSON an insight is written from (~1–3k tokens).
pub(crate) fn context(shared: &Shared, focus: &str, key: Option<&str>, mode: Mode) -> Value {
    let s = shared.current();
    let hist = shared.hist.read().unwrap();
    let sys = &s.system;
    let gb = |b: u64| (b as f64 / 1073741824.0 * 10.0).round() / 10.0;
    let r1 = |x: f64| (x * 10.0).round() / 10.0;

    let mut tops = serde_json::Map::new();
    let resources: Vec<Res> = match Res::parse(focus) {
        Some(r) => vec![r],
        None => vec![Res::Cpu, Res::Memory, Res::Io, Res::Gpu, Res::Faults, Res::Net],
    };
    for r in &resources {
        let items: Vec<Value> = analysis::top(&s.apps, &s.procs, *r, 6, sys, None)
            .into_iter()
            .map(|t| json!({"name": t.label, "value": t.display, "share_pct": r1(t.share * 100.0), "procs": t.count,
                            "top_members": t.members.iter().map(|m| format!("{} {}", m.label, r.fmt(m.value))).collect::<Vec<_>>()}))
            .collect();
        tops.insert(r.key().into(), Value::Array(items));
    }
    let projects: Vec<Value> = analysis::top(&s.projects, &s.procs, Res::Cpu, 6, sys, None)
        .into_iter()
        .chain(analysis::top(&s.projects, &s.procs, Res::Memory, 6, sys, None))
        .filter(|t| t.kind == "project")
        .map(|t| json!({"project": t.label, "procs": t.count, "value": t.display}))
        .collect();

    let pts = hist.since(10);
    let trend = |f: fn(&crate::store::SysPoint) -> f32| -> Value {
        if pts.is_empty() {
            return Value::Null;
        }
        let v: Vec<f32> = pts.iter().map(f).collect();
        let avg = v.iter().sum::<f32>() / v.len() as f32;
        let min = v.iter().cloned().fold(f32::MAX, f32::min);
        let max = v.iter().cloned().fold(f32::MIN, f32::max);
        json!({"start": v[0].round(), "end": v[v.len() - 1].round(), "avg": avg.round(), "min": min.round(), "max": max.round()})
    };

    let mut focus_group = Value::Null;
    if let Some(k) = key {
        let groups = s.groups(mode);
        if let Some(g) = groups.iter().find(|g| g.key == k) {
            let by_pid: HashMap<u32, &Proc> = s.procs.iter().map(|p| (p.pid, p)).collect();
            let mut members: Vec<&Proc> = g.pids.iter().filter_map(|p| by_pid.get(p).copied()).collect();
            members.sort_by(|a, b| (b.cpu * 1e9 + b.private as f64).total_cmp(&(a.cpu * 1e9 + a.private as f64)));
            focus_group = json!({
                "name": g.label, "kind": g.kind, "procs": g.count,
                "cpu_pct": r1(g.cpu), "memory": bytes(g.private as f64), "io_per_s": bytes(g.io),
                "faults_per_s": r1(g.faults), "handles": g.handles, "tcp": g.conns, "listening": g.listen,
                "cpu_trend_10min": hist.spark(mode, &g.key, Res::Cpu).iter().step_by(6).map(|v| v.round()).collect::<Vec<_>>(),
                "memory_mb_trend_10min": hist.spark(mode, &g.key, Res::Memory).iter().step_by(6).map(|v| v.round()).collect::<Vec<_>>(),
                "members": members.iter().take(12).map(|p| json!({
                    "pid": p.pid, "name": p.label, "project": p.project, "cpu_pct": r1(p.cpu),
                    "memory": bytes(p.private as f64), "io_per_s": bytes(p.io()), "handles": p.handles,
                    "age_min": (now_ms() / 1000).saturating_sub(p.started) / 60, "idle_min": p.idle_secs / 60, "listening": p.listen,
                })).collect::<Vec<_>>(),
            });
        }
    }

    json!({
        "focus": focus,
        "local_time": chrono::Local::now().format("%a %H:%M").to_string(),
        "machine": {"cores": sys.cpu.cores, "ram_gb": gb(sys.mem.total), "commit_limit_gb": gb(sys.mem.commit_limit), "on_ac_power": sys.on_ac, "battery_pct": sys.battery},
        "now": {
            "headline": s.headline.text,
            "cpu_pct": r1(sys.cpu.util), "cpu_clock_pct_of_base": r1(sys.cpu.perf), "cpu_queue": r1(sys.cpu.queue), "busiest_core_pct": r1(sys.cpu.max_core),
            "commit_gb": gb(sys.mem.commit), "commit_pct": r1(sys.commit_pct()), "ram_available_gb": gb(sys.mem.avail),
            "hard_fault_reads_per_s": r1(sys.mem.page_reads_s),
            "disks": sys.disks.iter().map(|d| json!({"disk": d.name, "busy_pct": r1(d.active), "latency_ms": r1(d.latency_ms), "queue": r1(d.queue)})).collect::<Vec<_>>(),
            "volumes": sys.volumes.iter().map(|v| json!({"drive": v.mount, "free_gb": gb(v.free), "total_gb": gb(v.total)})).collect::<Vec<_>>(),
            "gpu_pct": r1(sys.gpu.util),
            "net_in_per_s": bytes(sys.net.rx_bps), "net_out_per_s": bytes(sys.net.tx_bps),
            "tcp_established": sys.net.established, "tcp_time_wait": sys.net.time_wait,
            "processes": sys.counts.processes, "handles": sys.counts.handles,
        },
        "trend_10min": {"cpu_pct": trend(|p| p.cpu), "commit_pct": trend(|p| p.commit), "disk_busy_pct": trend(|p| p.disk), "disk_latency_ms": trend(|p| p.lat)},
        "findings": s.findings.iter().map(|f| json!({"level": f.level, "title": f.title, "detail": f.detail, "culprits": f.culprits, "active_min": (now_ms()/1000).saturating_sub(f.since) / 60})).collect::<Vec<_>>(),
        "top_by_app": tops,
        "top_projects": projects,
        "focus_group": focus_group,
    })
}
