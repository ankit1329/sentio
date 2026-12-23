//! The services that can write insights. Everything specific to one of them (models and
//! prices, how a key looks, how to find a login, how to send a request) lives in its own
//! file under `provider/`; the rest of Sentio only ever says "AI".
//!
//! To add one: write `provider/<name>.rs` with a `PROVIDER` and a `call`, then list it in
//! `ALL` and in `call` below. Settings, the popup and the command line follow by themselves.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

mod anthropic;

pub struct Model {
    pub id: &'static str,
    pub label: &'static str,
    /// USD per million tokens.
    pub input: f64,
    pub output: f64,
}

pub struct Provider {
    pub id: &'static str,
    pub label: &'static str,
    /// What Settings offers, cheapest first; the first one is the default.
    pub models: &'static [Model],
    /// (model, effort) pairs the model check compares.
    pub candidates: &'static [(&'static str, &'static str)],
    pub key_placeholder: &'static str,
    pub key_prefix: &'static str,
    /// Another way to sign in, for people who don't want to paste a key.
    pub login_command: Option<&'static str>,
    /// Name of the saved key in Windows Credential Manager.
    credential: &'static str,
    /// True when the environment or a saved login already has credentials.
    signed_in: fn() -> bool,
    /// Price of a model that is not in `models`.
    other_price: fn(&str) -> (f64, f64),
}

pub static ALL: &[&Provider] = &[&anthropic::PROVIDER];

/// The provider with this id, or the first one.
pub fn get(id: &str) -> &'static Provider {
    ALL.iter().find(|p| p.id == id).copied().unwrap_or(ALL[0])
}

pub struct Spend {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// One question, answered as a `T`. Blocks; the network stack exists only meanwhile.
pub fn call<T: DeserializeOwned + JsonSchema>(p: &Provider, model: &str, effort: &str, system: &str, user: String) -> Result<(T, Spend), String> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let key = p.stored_key();
    #[allow(clippy::match_single_binding)] // one arm per provider
    match p.id {
        _ => rt.block_on(anthropic::call(key, model, effort, system, user)),
    }
}

type CachedKey = Option<(&'static str, Instant, Option<String>)>;
static KEY_CACHE: Mutex<CachedKey> = Mutex::new(None);

impl Provider {
    /// The key saved for Sentio only (Settings › AI), encrypted for this Windows user by
    /// Credential Manager and kept out of the environment so no other tool picks it up.
    /// Read at most every 15 s.
    pub fn stored_key(&self) -> Option<String> {
        let mut c = KEY_CACHE.lock().unwrap();
        if let Some((id, t, k)) = c.as_ref()
            && *id == self.id
            && t.elapsed() < Duration::from_secs(15)
        {
            return k.clone();
        }
        let k = crate::win::cred_read(self.credential).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        *c = Some((self.id, Instant::now(), k.clone()));
        k
    }

    /// Saves (or, with an empty key, removes) the Sentio-only key.
    pub fn set_key(&self, key: &str) -> Result<(), String> {
        let key = key.trim();
        *KEY_CACHE.lock().unwrap() = None;
        if key.is_empty() {
            crate::win::cred_delete(self.credential);
            return Ok(());
        }
        if !key.starts_with(self.key_prefix) || key.len() < 24 || key.chars().any(char::is_whitespace) {
            return Err(format!("That does not look like an {} API key (they start with {}).", self.label, self.key_prefix));
        }
        if crate::win::cred_write(self.credential, self.id, key) {
            Ok(())
        } else {
            Err("Windows Credential Manager refused to save the key.".into())
        }
    }

    /// `…abcd` for a saved key, so the page can show which one is in use.
    pub fn key_hint(&self) -> Option<String> {
        self.stored_key().map(|k| format!("…{}", &k[k.len().saturating_sub(4)..]))
    }

    pub fn has_credentials(&self) -> bool {
        self.stored_key().is_some() || (self.signed_in)()
    }

    pub fn no_credentials(&self) -> String {
        match self.login_command {
            Some(c) => format!("No AI key yet. Paste one in Settings, or run `{c}` and restart Sentio."),
            None => "No AI key yet. Paste one in Settings.".into(),
        }
    }

    /// USD per million tokens (input, output). Unknown models are priced high on purpose.
    pub fn price(&self, model: &str) -> (f64, f64) {
        self.models.iter().find(|m| model.starts_with(m.id)).map_or_else(|| (self.other_price)(model), |m| (m.input, m.output))
    }

    /// What the Settings page needs to know.
    pub fn describe(&self) -> Value {
        json!({
            "id": self.id, "label": self.label, "key_placeholder": self.key_placeholder, "login_command": self.login_command,
            "models": self.models.iter().map(|m| json!({"id": m.id, "label": m.label, "input": m.input, "output": m.output})).collect::<Vec<_>>(),
            "candidates": self.candidates.iter().map(|(m, e)| {
                let label = self.models.iter().find(|x| x.id == *m).map_or(*m, |x| x.label);
                format!("{label} ({e})")
            }).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_are_consistent() {
        for p in ALL {
            assert!(!p.models.is_empty(), "{}", p.id);
            for (m, _) in p.candidates {
                assert!(p.models.iter().any(|x| x.id == *m), "{m} is checked but not offered");
            }
            assert!(p.set_key("nonsense").is_err());
        }
        assert_eq!(get("no such provider").id, ALL[0].id);
    }
}
