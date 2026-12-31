//! How much of each AI's plan is used: Claude Code, Codex and Antigravity, each asked through its
//! own official CLI, with the login that CLI keeps. Pitlane reads the answer and no token.
//!
//! None of them answers at once (one to four seconds), so what was last read is kept in
//! `~/.pitlane/usage.json` and shown with its age while a new reading is on its way. A reading
//! that fails keeps the meters it had and says why.

use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::accounts::{self, Account, unix_of};
use crate::time::now_secs;

/// How long a CLI may take to answer.
const WITHIN: Duration = Duration::from_secs(20);

pub use crate::engine::Agent as Provider;
use crate::engine::{self, Model};

/// One meter of a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meter {
    /// `5h`, `week`, or the length it was given in (`3h`, `30d`).
    pub window: String,
    /// The models it counts, when it does not count them all (`Gemini Models`, `Fable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Percent used, 0 to 100.
    pub used: f64,
    /// Unix seconds; 0 when not said.
    #[serde(default)]
    pub resets_at: u64,
}

/// Limit resets the provider gave this login and that are still unused. Only shown: using one is
/// yours, in the provider's own app.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Resets {
    pub left: u32,
    /// The ones it describes, the first to expire first; it may describe fewer than `left`.
    #[serde(default)]
    pub each: Vec<Reset>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Reset {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// Unix seconds; 0 when not said.
    #[serde(default)]
    pub given_at: u64,
    /// Unix seconds; 0 when it does not expire.
    #[serde(default)]
    pub expires_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    #[default]
    Ok,
    /// Its CLI is not on this machine.
    Missing,
    /// Its CLI is here and nobody is signed in to it.
    SignedOut,
    /// Asked, and it did not say; the meters are from before.
    Failed,
}

/// One login of one provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub provider: Provider,
    /// Pitlane's name for the login (`default`).
    pub account: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default)]
    pub meters: Vec<Meter>,
    /// Whether extra usage past the plan is on, when said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<bool>,
    /// None when the provider does not say, which is not the same as having none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets: Option<Resets>,
    /// When the meters were read (unix seconds); 0 when never.
    #[serde(default)]
    pub at: u64,
    #[serde(default)]
    pub standing: Standing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The models this login can work with, as its CLI lists them.
    #[serde(default)]
    pub models: Vec<Model>,
}

impl Source {
    fn new(provider: Provider, account: &str) -> Self {
        Self { provider, account: account.to_owned(), plan: None, meters: Vec::new(), extra: None, resets: None, at: 0, standing: Standing::Ok, error: None, models: Vec::new() }
    }

    fn not(mut self, standing: Standing, why: impl Into<String>) -> Self {
        self.standing = standing;
        self.error = Some(why.into());
        self
    }
}

fn path(home: &Path) -> PathBuf {
    home.join("usage.json")
}

/// What was last read, as it was then.
pub fn load(home: &Path) -> Vec<Source> {
    std::fs::read_to_string(path(home)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save(home: &Path, all: &[Source]) -> anyhow::Result<()> {
    std::fs::create_dir_all(home)?;
    crate::fsutil::write_atomic(&path(home), serde_json::to_string_pretty(all)?)
}

/// Takes `new` in: in place of the same login's, whose meters it keeps when it could not read any.
pub fn take(all: &mut Vec<Source>, mut new: Source) {
    match all.iter_mut().find(|s| s.provider == new.provider && s.account == new.account) {
        Some(old) => {
            if new.models.is_empty() {
                new.models = std::mem::take(&mut old.models);
            }
            if new.standing == Standing::Failed {
                new.meters = std::mem::take(&mut old.meters);
                (new.at, new.extra) = (old.at, old.extra);
                new.resets = old.resets.take();
                new.plan = new.plan.or(old.plan.take());
            }
            *old = new;
        }
        None => all.push(new),
    }
    all.sort_by_key(|s| s.provider as u8);
}

/// Claude Code's meters for one account, as its /usage shows them.
pub fn claude(account: &Account, home: &Path, bin: &str) -> Source {
    let mut s = Source { models: engine::claude_models(), ..Source::new(Provider::Claude, &account.id) };
    match accounts::live_usage(account, home, bin) {
        Ok(u) => {
            s.meters = u
                .limits
                .into_iter()
                .map(|l| Meter { window: if l.kind == "session" { "5h".into() } else { "week".into() }, group: l.model, used: l.percent, resets_at: l.resets_at })
                .collect();
            s.extra = u.extra_usage;
            s.resets = u.resets_left.map(|left| Resets { left, each: Vec::new() });
            s.at = now_secs();
            s
        }
        Err(e) if !on_path(bin) => s.not(Standing::Missing, e),
        // Asked only when the meters did not come: it is one more process.
        Err(e) => {
            let st = accounts::status(account, home, bin);
            s.plan = st.plan_name;
            s.not(if !st.logged_in && st.problem.is_none() { Standing::SignedOut } else { Standing::Failed }, e)
        }
    }
}

/// Codex's meters, from `codex app-server` (the interface OpenAI gives to programs that embed it).
pub fn codex(bin: &str) -> Source {
    let s = Source::new(Provider::Codex, "default");
    if !on_path(bin) {
        return s.not(Standing::Missing, format!("{bin} is not installed"));
    }
    match ask_codex(bin, &[("account/read", json!({})), ("account/rateLimits/read", Value::Null), ("model/list", json!({}))]) {
        Ok(a) => Source { models: engine::codex_models(&a[2]), ..codex_in(s, &a[0], &a[1]) },
        Err(e) => s.not(Standing::Failed, e),
    }
}

/// Antigravity's meters, from `agy usage --json`.
pub fn antigravity(bin: &str) -> Source {
    let s = Source::new(Provider::Antigravity, "default");
    if !on_path(bin) {
        return s.not(Standing::Missing, format!("{bin} is not installed"));
    }
    let ask = |args: &[&str]| {
        let mut cmd = Command::new(bin);
        cmd.args(args).stdin(Stdio::null()).stderr(Stdio::null());
        crate::procs::output_within(&mut cmd, WITHIN)
    };
    // Its models beside its meters: two processes, and the reading takes as long as the slower.
    let (usage, models) = std::thread::scope(|t| {
        let models = t.spawn(|| ask(&["models"]).ok().flatten().map(|o| engine::antigravity_models(&String::from_utf8_lossy(&o))).unwrap_or_default());
        (ask(&["usage", "--json"]), models.join().unwrap_or_default())
    });
    let s = Source { models, ..s };
    match usage {
        Ok(Some(out)) => match serde_json::from_slice::<Value>(&out) {
            Ok(v) => antigravity_in(s, &v),
            Err(_) => s.not(Standing::Failed, "it did not answer about usage"),
        },
        Ok(None) => s.not(Standing::Failed, format!("{bin} took longer than {} seconds", WITHIN.as_secs())),
        Err(e) => s.not(Standing::Failed, format!("could not run {bin}: {e}")),
    }
}

fn on_path(bin: &str) -> bool {
    if bin.contains(std::path::MAIN_SEPARATOR) {
        return Path::new(bin).is_file();
    }
    std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p).any(|d| d.join(bin).is_file() || cfg!(windows) && ["exe", "cmd"].iter().any(|e| d.join(format!("{bin}.{e}")).is_file()))
    })
}

/// Asks `codex app-server` each of `calls` and returns the answers in their order. It is its own
/// process, ended here; the app-server Codex may keep for itself is left alone.
pub fn ask_codex(bin: &str, calls: &[(&str, Value)]) -> Result<Vec<Value>, String> {
    use crate::sys::OwnGroup as _;
    let mut child = Command::new(bin)
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .own_group()
        .spawn()
        .map_err(|e| format!("could not run {bin}: {e}"))?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    let stdout = child.stdout.take();
    std::thread::spawn(move || {
        for line in stdout.into_iter().flat_map(|o| std::io::BufReader::new(o).lines()).map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str(&line)
                && tx.send(v).is_err()
            {
                break;
            }
        }
    });
    let mut asked = String::new();
    let mut say = |v: Value| asked.push_str(&format!("{v}\n"));
    say(json!({ "id": 0, "method": "initialize", "params": { "clientInfo": { "name": "pitlane", "title": "Pitlane", "version": env!("CARGO_PKG_VERSION") } } }));
    say(json!({ "method": "initialized" }));
    for (i, (method, params)) in calls.iter().enumerate() {
        let mut v = json!({ "id": i + 1, "method": method });
        if !params.is_null() {
            v["params"] = params.clone();
        }
        say(v);
    }
    // Held open until every answer is in: it ends with its stdin.
    let mut stdin = child.stdin.take();
    let wrote = stdin.as_mut().map(|s| s.write_all(asked.as_bytes()).and_then(|()| s.flush()));
    let until = Instant::now() + WITHIN;
    let mut out: Vec<Option<Value>> = vec![None; calls.len()];
    let mut err = matches!(wrote, Some(Err(_)) | None).then(|| "it closed before it was asked".to_owned());
    while err.is_none() && out.iter().any(Option::is_none) {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(v) => {
                let Some(i) = v["id"].as_u64().and_then(|i| (i as usize).checked_sub(1)).filter(|i| *i < out.len()) else { continue };
                // An answer that is an error is an answer: the caller reads what it says.
                out[i] = Some(if v["error"].is_null() { v["result"].clone() } else { json!({ "error": v["error"]["message"] }) });
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => err = Some(format!("{bin} took longer than {} seconds", WITHIN.as_secs())),
            Err(_) => err = Some(format!("{bin} ended without answering")),
        }
    }
    drop(stdin);
    crate::procs::end_group(pid, Duration::from_millis(300));
    let _ = child.wait();
    match err {
        Some(e) => Err(e),
        None => Ok(out.into_iter().flatten().collect()),
    }
}

/// A window by its length in minutes, in the words `Meter::window` uses.
fn window(minutes: u64) -> String {
    match minutes {
        300 => "5h".into(),
        10080 => "week".into(),
        m if m >= 1440 => format!("{}d", m / 1440),
        m if m >= 60 => format!("{}h", m / 60),
        m => format!("{m}min"),
    }
}

fn codex_in(mut s: Source, account: &Value, limits: &Value) -> Source {
    if account["account"].is_null() && account["error"].is_null() {
        return s.not(Standing::SignedOut, "nobody is signed in to Codex");
    }
    s.plan = account["account"]["planType"].as_str().map(str::to_owned);
    if let Some(e) = limits["error"].as_str() {
        return s.not(Standing::Failed, e);
    }
    // Every limit it has, the plan's own one without a name; older answers carry only that one.
    let all: Vec<&Value> = match limits["rateLimitsByLimitId"].as_object() {
        Some(m) if !m.is_empty() => m.values().collect(),
        _ => vec![&limits["rateLimits"]],
    };
    for l in all {
        for w in ["primary", "secondary"] {
            let w = &l[w];
            if let Some(used) = w["usedPercent"].as_f64() {
                s.meters.push(Meter {
                    window: window(w["windowDurationMins"].as_u64().unwrap_or(0)),
                    group: l["limitName"].as_str().map(str::to_owned),
                    used,
                    resets_at: w["resetsAt"].as_u64().unwrap_or(0),
                });
            }
        }
    }
    s.meters.sort_by_key(|m| (m.group.clone(), m.window == "week"));
    s.extra = limits["rateLimits"]["credits"]["hasCredits"].as_bool();
    s.resets = resets_in(&limits["rateLimitResetCredits"]);
    s.at = now_secs();
    s
}

fn resets_in(v: &Value) -> Option<Resets> {
    let left = v["availableCount"].as_u64()? as u32;
    let text = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let mut each: Vec<Reset> = v["credits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["status"] == "available")
        .map(|c| Reset { title: text(&c["title"]), about: text(&c["description"]), given_at: c["grantedAt"].as_u64().unwrap_or(0), expires_at: c["expiresAt"].as_u64().unwrap_or(0) })
        .collect();
    each.sort_by_key(|r| if r.expires_at == 0 { u64::MAX } else { r.expires_at });
    Some(Resets { left, each })
}

fn antigravity_in(mut s: Source, v: &Value) -> Source {
    let Some(groups) = v["command"]["data"]["groups"].as_array() else {
        let said = v["response"].as_str().or(v["error"].as_str()).unwrap_or("it did not answer about usage").trim().to_owned();
        let out = ["sign in", "signed in", "log in", "login", "authenticat"].iter().any(|w| said.to_lowercase().contains(w));
        return s.not(if out { Standing::SignedOut } else { Standing::Failed }, said);
    };
    for g in groups {
        for b in g["buckets"].as_array().into_iter().flatten() {
            let Some(left) = b["remaining_fraction"].as_f64() else { continue };
            s.meters.push(Meter {
                window: match b["window"].as_str().unwrap_or_default() {
                    "weekly" => "week".into(),
                    w => w.to_owned(),
                },
                group: g["name"].as_str().map(str::to_owned),
                used: ((1.0 - left) * 1000.0).round() / 10.0,
                resets_at: b["reset_time"].as_str().and_then(unix_of).unwrap_or(0),
            });
        }
    }
    s.at = now_secs();
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_says_its_windows_by_their_length() {
        let limits = json!({ "rateLimits": { "credits": { "hasCredits": false } }, "rateLimitsByLimitId": { "codex": { "limitName": null,
            "primary": { "usedPercent": 40, "windowDurationMins": 300, "resetsAt": 11 }, "secondary": { "usedPercent": 14, "windowDurationMins": 10080, "resetsAt": 22 } } } });
        let s = codex_in(Source::new(Provider::Codex, "default"), &json!({ "account": { "type": "chatgpt", "planType": "pro" } }), &limits);
        let m: Vec<_> = s.meters.iter().map(|m| (m.window.as_str(), m.used, m.resets_at)).collect();
        assert_eq!(m, [("5h", 40.0, 11), ("week", 14.0, 22)]);
        assert_eq!((s.plan.as_deref(), s.standing, s.extra), (Some("pro"), Standing::Ok, Some(false)));
        let out = codex_in(Source::new(Provider::Codex, "default"), &json!({ "account": null }), &json!({ "error": "x" }));
        assert_eq!(out.standing, Standing::SignedOut);
    }

    #[test]
    fn codex_resets_come_with_the_first_to_expire_first() {
        let credit = |t: &str, status: &str, exp: Value| json!({ "id": "x", "title": t, "description": " ", "grantedAt": 5, "expiresAt": exp, "resetType": "codexRateLimits", "status": status });
        let r = resets_in(&json!({ "availableCount": 3, "credits": [credit("never", "available", Value::Null), credit("used", "redeemed", json!(1)), credit("soon", "available", json!(9))] })).unwrap();
        assert_eq!((r.left, r.each.iter().map(|r| r.title.as_deref().unwrap()).collect::<Vec<_>>()), (3, vec!["soon", "never"]));
        assert_eq!((r.each[0].about.as_deref(), r.each[0].expires_at, r.each[1].expires_at), (None, 9, 0));
        assert_eq!(resets_in(&json!({ "availableCount": 0, "credits": null })), Some(Resets::default()));
        assert_eq!(resets_in(&Value::Null), None, "an older Codex does not say");
    }

    #[test]
    fn antigravity_says_what_is_left_and_we_say_what_is_used() {
        let v = json!({ "command": { "data": { "groups": [{ "name": "Gemini Models", "buckets": [
            { "window": "weekly", "remaining_fraction": 0.9915441, "reset_time": "2027-01-06T01:11:30Z" }, { "window": "5h", "remaining_fraction": 1 }] }] } } });
        let s = antigravity_in(Source::new(Provider::Antigravity, "default"), &v);
        assert_eq!(s.meters[0], Meter { window: "week".into(), group: Some("Gemini Models".into()), used: 0.8, resets_at: 1_799_197_890 });
        assert_eq!((s.meters[1].used, s.meters[1].resets_at), (0.0, 0));
        let out = antigravity_in(Source::new(Provider::Antigravity, "default"), &json!({ "response": "Please sign in first" }));
        assert_eq!(out.standing, Standing::SignedOut);
    }

    #[test]
    fn a_reading_that_fails_keeps_the_last_meters_and_their_age() {
        let mut all = Vec::new();
        let mut good = Source::new(Provider::Codex, "default");
        good.meters.push(Meter { window: "week".into(), group: None, used: 14.0, resets_at: 0 });
        (good.at, good.plan) = (100, Some("pro".into()));
        take(&mut all, good);
        take(&mut all, Source::new(Provider::Claude, "default"));
        take(&mut all, Source::new(Provider::Codex, "default").not(Standing::Failed, "slow"));
        assert_eq!(all.iter().map(|s| s.provider).collect::<Vec<_>>(), [Provider::Claude, Provider::Codex]);
        assert_eq!((all[1].at, all[1].meters.len(), all[1].plan.as_deref(), all[1].standing), (100, 1, Some("pro"), Standing::Failed));
        take(&mut all, Source::new(Provider::Codex, "default").not(Standing::SignedOut, "out"));
        assert!(all[1].meters.is_empty(), "signed out, the old meters are nobody's");
    }

    #[test]
    #[ignore = "asks the real CLIs, with your logins"]
    fn the_real_ones_answer() {
        let t = Instant::now();
        for s in [codex("codex"), antigravity("agy")] {
            println!("{:?} {:?} {:?} {:?} after {:.1}s", s.provider, s.standing, s.plan, s.meters, t.elapsed().as_secs_f32());
            println!("  {:?}", s.models.iter().map(|m| format!("{} {:?}", m.id, m.efforts)).collect::<Vec<_>>());
            assert!(s.standing != Standing::Ok || !s.meters.is_empty() && !s.models.is_empty());
        }
    }

    #[test]
    fn a_missing_cli_is_said_at_once() {
        assert_eq!(codex("pitlane-no-such-cli").standing, Standing::Missing);
        assert_eq!(antigravity("pitlane-no-such-cli").standing, Standing::Missing);
    }
}
