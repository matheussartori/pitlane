//! `pit telegram`: the bot that brings your calls and the runs to your phone.

use std::io::{BufRead, IsTerminal};
use std::process::ExitCode;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use super::daemon;
use crate::cli::TelegramCmd;
use crate::term::{ACCENT, DONE, FAIL, paint};

pub fn telegram(cmd: Option<TelegramCmd>) -> Result<ExitCode> {
    let mut d = daemon()?;
    let status = match cmd {
        None => d.telegram()?,
        Some(TelegramCmd::Token) => {
            if std::io::stdin().is_terminal() {
                eprintln!("Paste the token @BotFather gave you, then press Enter:");
            }
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line).context("could not read the token")?;
            d.telegram_set(json!({ "token": line.trim() }))?
        }
        Some(TelegramCmd::On) => d.telegram_set(json!({ "enabled": true }))?,
        Some(TelegramCmd::Off) => d.telegram_set(json!({ "enabled": false }))?,
        Some(TelegramCmd::Unpair) => d.telegram_set(json!({ "unpair": true }))?,
        Some(TelegramCmd::Pair) => {
            let p = d.telegram_pair()?;
            let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
            println!("Open {} on your phone and press Start,", paint(ACCENT, &s("link")));
            println!("or send @{} this: /start {}", s("bot"), paint(ACCENT, &s("code")));
            println!("The code works for {} minutes.", p.get("minutes").and_then(Value::as_u64).unwrap_or(10));
            return Ok(ExitCode::SUCCESS);
        }
    };
    print_status(&status);
    Ok(ExitCode::SUCCESS)
}

fn print_status(s: &Value) {
    let b = |k: &str| s.get(k).and_then(Value::as_bool).unwrap_or(false);
    let t = |k: &str| s.get(k).and_then(Value::as_str).map(str::to_owned);
    let state = if !b("enabled") {
        paint(FAIL, "off")
    } else if b("online") {
        paint(DONE, "on")
    } else {
        paint(ACCENT, "on, not connected")
    };
    println!("Telegram bot: {state}");
    match t("bot") {
        Some(bot) => println!("  bot: @{bot}"),
        None if b("has_token") => println!("  bot: token given{}", if b("token_from_env") { " (PITLANE_TELEGRAM_TOKEN)" } else { "" }),
        None => println!("  bot: no token yet; `pit telegram token`"),
    }
    match (b("paired"), t("paired_as")) {
        (true, who) => println!("  paired with: {}", who.unwrap_or_else(|| "a chat".into())),
        (false, _) => println!("  not paired; `pit telegram pair`"),
    }
    if let Some(e) = t("error") {
        println!("  {}", paint(FAIL, &e));
    }
}
