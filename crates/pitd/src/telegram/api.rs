//! The Bot API over `curl`, as Pitlane does git: through the CLI, no HTTP client linked in. The
//! token never appears in a command line (anyone on the Mac can list those): the call goes to
//! curl's standard input as a config, URL and body together.

use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// The curl waiting on a long poll, if any: killed when the daemon closes, so nothing the bot
/// started is left behind.
static POLLING: AtomicU32 = AtomicU32::new(0);

pub fn kill_poll() {
    let pid = POLLING.swap(0, Ordering::SeqCst);
    if pid != 0 {
        // SAFETY: a signal to a pid this process spawned; no pointers.
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    }
}

#[derive(Debug)]
pub enum CallError {
    /// Telegram refused the call: its code and description (401 is a wrong token).
    Refused { code: i64, description: String, retry_after: Option<u64> },
    /// It never got an answer: offline, curl missing, a timeout.
    Transport(anyhow::Error),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused { code, description, .. } => write!(f, "Telegram said {code}: {description}"),
            Self::Transport(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for CallError {}

#[derive(Clone)]
pub struct Api {
    token: String,
}

impl Api {
    pub fn new(token: String) -> Self {
        Self { token }
    }

    /// Calls `method` with a JSON body; answers its `result`.
    pub async fn call(&self, method: &str, body: &Value) -> Result<Value, CallError> {
        self.call_within(method, body, Duration::from_secs(20), false).await
    }

    /// `getUpdates` waiting up to `wait` for something to arrive.
    pub async fn poll(&self, offset: i64, wait: Duration) -> Result<Value, CallError> {
        let body = serde_json::json!({ "offset": offset, "timeout": wait.as_secs(), "allowed_updates": ["message", "callback_query"] });
        self.call_within("getUpdates", &body, wait + Duration::from_secs(15), true).await
    }

    async fn call_within(&self, method: &str, body: &Value, limit: Duration, polling: bool) -> Result<Value, CallError> {
        if !method.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(CallError::Transport(anyhow!("{method:?} is not a Bot API method")));
        }
        let config = curl_config(&self.token, method, body);
        let out = run_curl(&config, limit, polling).await.map_err(CallError::Transport)?;
        answer(&out)
    }

    /// Calls `method` with a multipart form: `fields` as text, `files` as (part, path) uploads.
    pub async fn upload(&self, method: &str, fields: &[(&str, String)], files: &[(String, &Path)]) -> Result<Value, CallError> {
        if !method.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(CallError::Transport(anyhow!("{method:?} is not a Bot API method")));
        }
        let config = form_config(&self.token, method, fields, files).map_err(CallError::Transport)?;
        let out = run_curl(&config, Duration::from_secs(120), false).await.map_err(CallError::Transport)?;
        answer(&out)
    }
}

/// Telegram's answer: its `result`, or why it refused.
fn answer(out: &[u8]) -> Result<Value, CallError> {
    let v: Value = serde_json::from_slice(out).map_err(|e| CallError::Transport(anyhow!("Telegram's answer is not JSON: {e}")))?;
    if v.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(v.get("result").cloned().unwrap_or(Value::Null));
    }
    Err(CallError::Refused {
        code: v.get("error_code").and_then(Value::as_i64).unwrap_or(0),
        description: v.get("description").and_then(Value::as_str).unwrap_or("no reason given").to_owned(),
        retry_after: v.pointer("/parameters/retry_after").and_then(Value::as_u64),
    })
}

async fn run_curl(config: &str, limit: Duration, polling: bool) -> Result<Vec<u8>> {
    let mut child = Command::new("curl")
        .args(["--silent", "--show-error", "--config", "-", "--max-time"])
        .arg(limit.as_secs().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("could not run curl")?;
    if polling {
        POLLING.store(child.id().unwrap_or(0), Ordering::SeqCst);
    }
    let mut stdin = child.stdin.take().context("curl has no input")?;
    stdin.write_all(config.as_bytes()).await?;
    drop(stdin);
    let out = child.wait_with_output().await;
    if polling {
        POLLING.store(0, Ordering::SeqCst);
    }
    let out = out?;
    // Telegram answers refusals with a JSON body too: read it whatever curl's status.
    if out.stdout.is_empty() {
        bail!("curl: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

/// curl's config for one call: inside double quotes, `\` and `"` are escaped and a line break is
/// `\n`. Compact JSON has no raw line breaks; the escapes keep any that would come.
fn curl_config(token: &str, method: &str, body: &Value) -> String {
    format!(
        "url = \"https://api.telegram.org/bot{}/{method}\"\nrequest = \"POST\"\nheader = \"Content-Type: application/json\"\ndata-binary = \"{}\"\n",
        quote(token),
        quote(&body.to_string())
    )
}

/// curl's config for a multipart call. A file goes as `part=@"path"`, so a path curl's form
/// syntax would read differently (a quote, a `;` or a line break in it) is refused.
fn form_config(token: &str, method: &str, fields: &[(&str, String)], files: &[(String, &Path)]) -> Result<String> {
    let mut c = format!("url = \"https://api.telegram.org/bot{}/{method}\"\n", quote(token));
    for (k, v) in fields {
        c.push_str(&format!("form-string = \"{}\"\n", quote(&format!("{k}={v}"))));
    }
    for (part, path) in files {
        let p = path.to_str().context("the image's path is not UTF-8")?;
        if !part.bytes().all(|b| b.is_ascii_alphanumeric()) || p.contains(['"', ';', '\n', '\r', '\\']) {
            bail!("cannot upload {p}");
        }
        c.push_str(&format!("form = \"{}\"\n", quote(&format!("{part}=@\"{p}\""))));
    }
    Ok(c)
}

fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c => o.push(c),
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_survives_curls_quoting() {
        let body = serde_json::json!({ "text": "a \"quoted\" \\ path\nand a line" });
        let cfg = curl_config("1:x", "sendMessage", &body);
        let line = cfg.lines().find(|l| l.starts_with("data-binary")).unwrap();
        assert_eq!(cfg.lines().count(), 4, "one line per option: {cfg}");
        let inner = line.trim_start_matches("data-binary = \"").trim_end_matches('"');
        let unquoted = inner.replace("\\\\", "\u{0}").replace("\\\"", "\"").replace('\u{0}', "\\");
        assert_eq!(serde_json::from_str::<Value>(&unquoted).unwrap(), body);
    }

    #[test]
    fn a_form_quotes_its_fields_and_refuses_odd_paths() {
        let cfg = form_config("1:x", "sendPhoto", &[("caption", "a \"b\"".into())], &[("photo".into(), Path::new("/b/1-a.webp"))]).unwrap();
        assert!(cfg.contains("form-string = \"caption=a \\\"b\\\"\"\n"), "{cfg}");
        assert!(cfg.contains("form = \"photo=@\\\"/b/1-a.webp\\\"\"\n"), "{cfg}");
        assert!(form_config("1:x", "sendPhoto", &[], &[("photo".into(), Path::new("/b/a;type=x.png"))]).is_err());
    }

    #[tokio::test]
    async fn a_method_name_cannot_reach_another_url() {
        let r = Api::new("1:x".into()).call("getMe/../../x", &Value::Null).await;
        assert!(matches!(r, Err(CallError::Transport(_))));
    }
}
