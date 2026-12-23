//! Anthropic's Claude models, through the official Rust SDK.

use anthropic::types::beta::messages::{
    BetaEffortLevel, BetaFallbacksParam, BetaJsonOutputFormat, BetaMessageParam, BetaOutputConfig, MessageCreateParams,
};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;

use super::{Model, Provider, Spend};

pub static PROVIDER: Provider = Provider {
    id: "anthropic",
    label: "Anthropic",
    models: &[
        Model { id: "claude-haiku-5-5", label: "Claude Haiku 5.5", input: 0.10, output: 0.50 },
        Model { id: "claude-sonnet-5-5", label: "Claude Sonnet 5.5", input: 2.0, output: 10.0 },
        Model { id: "claude-opus-5-5", label: "Claude Opus 5.5", input: 4.0, output: 20.0 },
    ],
    candidates: &[
        ("claude-haiku-5-5", "low"),
        ("claude-haiku-5-5", "medium"),
        ("claude-sonnet-5-5", "low"),
        ("claude-opus-5-5", "low"),
    ],
    key_placeholder: "sk-ant-…",
    key_prefix: "sk-ant-",
    login_command: Some("ant auth login"),
    credential: "Sentio/Anthropic API key",
    signed_in,
    other_price,
};

/// The SDK builds a client even with no credential, so look for one the way it would: a key
/// or token in the environment, or a login saved by `ant auth login`.
fn signed_in() -> bool {
    let env = |k: &str| std::env::var(k).map(|v| !v.trim().is_empty()).unwrap_or(false);
    if env("ANTHROPIC_API_KEY") || env("ANTHROPIC_AUTH_TOKEN") || env("ANTHROPIC_IDENTITY_TOKEN_FILE") || env("ANTHROPIC_IDENTITY_TOKEN") {
        return true;
    }
    let home = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default();
    let dir = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".config")).join("anthropic");
    std::fs::read_dir(dir).map(|mut d| d.next().is_some()).unwrap_or(false)
}

fn other_price(model: &str) -> (f64, f64) {
    match model {
        m if m.starts_with("claude-opus") => (5.0, 25.0),
        m if m.starts_with("claude-sonnet") => (3.0, 15.0),
        m if m.starts_with("claude-haiku") => (1.0, 5.0),
        m if m.starts_with("claude-fable-5-2") => (8.0, 40.0),
        _ => (10.0, 50.0),
    }
}

pub async fn call<T: DeserializeOwned + JsonSchema>(key: Option<String>, model: &str, effort: &str, system: &str, user: String) -> Result<(T, Spend), String> {
    // The Sentio-only key wins; otherwise whatever the SDK finds (env, `ant auth login`).
    let client = match key {
        Some(k) => anthropic::Client::new(k),
        None => anthropic::Client::from_env(),
    }
    .map_err(|e| format!("No AI credentials ({e}). Add an API key in Settings › AI, or run `ant auth login`."))?;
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
        let text = e.to_string();
        if text.contains("401") || text.contains("authentication") {
            format!("The API key was rejected. Check it in Settings. ({text})")
        } else {
            format!("The AI service answered with an error: {text}")
        }
    })?;
    let u = &msg.usage;
    let spend = Spend {
        input: u.input_tokens as u64,
        output: u.output_tokens as u64,
        cache_read: u.cache_read_input_tokens.unwrap_or(0) as u64,
        cache_write: u.cache_creation_input_tokens.unwrap_or(0) as u64,
    };
    let parsed = msg.parse_output::<T>().map_err(|e| format!("The AI gave no usable answer: {e}"))?;
    Ok((parsed, spend))
}
