//! `telegram.json` in Pitlane's home: the bot's token and the one chat it obeys. Only you can
//! read the file. `PITLANE_TELEGRAM_TOKEN` in the daemon's environment takes the token's place,
//! so a token need never be written down.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const ENV_TOKEN: &str = "PITLANE_TELEGRAM_TOKEN";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramConfig {
    /// Off until you turn it on: nothing reaches Telegram before that.
    pub enabled: bool,
    /// The token BotFather gave; empty when it comes from the environment.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token: String,
    /// The one chat the bot obeys and writes to, set by pairing. Every other chat is ignored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<i64>,
    /// Who paired, as Telegram names them: shown in the settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paired_as: Option<String>,
    /// One topic of the chat per repository (its path), so each one's calls stay together.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub topics: std::collections::BTreeMap<String, i64>,
}

pub fn path(home: &Path) -> PathBuf {
    home.join("telegram.json")
}

impl TelegramConfig {
    pub fn load(home: &Path) -> Self {
        std::fs::read_to_string(path(home)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> anyhow::Result<()> {
        pit_core::fsutil::write_private(&path(home), serde_json::to_string_pretty(self)?)
    }

    /// The token in force: the environment's, else the file's.
    pub fn token(&self) -> Option<String> {
        std::env::var(ENV_TOKEN).ok().filter(|t| !t.trim().is_empty()).or_else(|| Some(self.token.clone()).filter(|t| !t.is_empty())).map(|t| t.trim().to_owned())
    }

    /// Applies a patch from the settings: `enabled`, `token` (an empty one forgets it), `unpair`.
    pub fn patch(&mut self, p: &Value) {
        if let Some(e) = p.get("enabled").and_then(Value::as_bool) {
            self.enabled = e;
        }
        if let Some(t) = p.get("token").and_then(Value::as_str) {
            let t = t.trim();
            if t != self.token {
                // A new bot is a new conversation: the pairing was with the old one.
                self.chat = None;
                self.paired_as = None;
                self.topics.clear();
            }
            self.token = t.to_owned();
        }
        if p.get("unpair").and_then(Value::as_bool) == Some(true) {
            self.chat = None;
            self.paired_as = None;
            self.topics.clear();
        }
    }
}

/// A token as Telegram makes them (`<bot id>:<secret>`), so a typo is caught before any call.
pub fn plausible_token(t: &str) -> bool {
    let Some((id, secret)) = t.split_once(':') else { return false };
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && secret.len() >= 30 && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_new_token_forgets_the_pairing() {
        let mut c = TelegramConfig { enabled: true, token: "1:a".into(), chat: Some(7), paired_as: Some("@me".into()), ..Default::default() };
        c.patch(&json!({ "token": "1:a" }));
        assert_eq!(c.chat, Some(7));
        c.patch(&json!({ "token": "2:b" }));
        assert_eq!(c.chat, None);
        c.chat = Some(7);
        c.patch(&json!({ "unpair": true }));
        assert_eq!((c.chat, c.enabled), (None, true));
    }

    #[test]
    fn only_tokens_shaped_like_telegrams_pass() {
        assert!(plausible_token("123456:AAFakeTokenForTestsOnly0123456-_q"));
        assert!(!plausible_token("123456"));
        assert!(!plausible_token("abc:AAFakeTokenForTestsOnly0123456q"));
        assert!(!plausible_token("123:short"));
        assert!(!plausible_token("123:AAFakeTokenForTestsOnly0123456\"q"));
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_yours_alone() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        TelegramConfig { token: "1:x".into(), ..Default::default() }.save(d.path()).unwrap();
        let mode = std::fs::metadata(path(d.path())).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
        assert_eq!(TelegramConfig::load(d.path()).token, "1:x");
    }
}
