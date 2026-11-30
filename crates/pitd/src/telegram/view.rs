//! What the bot's messages look like: Telegram's HTML, coloured buttons, and Pitlane's words in
//! the app's language (English, or Portuguese when the app speaks it).

use std::path::Path;
use std::sync::OnceLock;

use pit_core::cards::{Card, CardState, Question};
use pit_core::runs::{Approval, RunMeta, RunState};
use serde_json::{Value, json};

/// The app's language, for the bot's own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct L {
    pub pt: bool,
}

impl L {
    pub fn of(home: &Path) -> Self {
        let lang = pit_core::prefs::Prefs::load(home).ui_language;
        let pt = match lang.as_str() {
            "system" | "" => system_speaks_pt(),
            l => l.starts_with("pt"),
        };
        Self { pt }
    }

    /// The English words, or their Portuguese.
    pub fn t<'a>(self, en: &'a str, pt: &'a str) -> &'a str {
        if self.pt { pt } else { en }
    }
}

fn system_speaks_pt() -> bool {
    static PT: OnceLock<bool> = OnceLock::new();
    *PT.get_or_init(|| {
        let locale = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleLocale"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_else(|| std::env::var("LANG").unwrap_or_default());
        locale.trim().starts_with("pt")
    })
}

/// Text as Telegram's HTML reads it.
pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// At most `n` characters, with an ellipsis when cut.
pub fn clip(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        return s.to_owned();
    }
    let mut o: String = s.chars().take(n.saturating_sub(1)).collect();
    o.push('…');
    o
}

/// A time Telegram shows in the reader's own clock and language: "in 8 minutes", "5 min ago".
pub fn when(unix: u64, fallback: &str) -> String {
    format!("<tg-time unix=\"{unix}\" format=\"r\">{}</tg-time>", esc(fallback))
}

pub fn quote(s: &str, expandable: bool) -> String {
    if s.trim().is_empty() {
        return String::new();
    }
    let tag = if expandable { "<blockquote expandable>" } else { "<blockquote>" };
    format!("{tag}{}</blockquote>", esc(&clip(s, 1500)))
}

pub fn repo_name(root: &Path) -> String {
    root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string())
}

/// A button that answers through the bot (`data` is the action's token).
pub fn button(text: &str, data: &str) -> Value {
    json!({ "text": text, "callback_data": data })
}

/// A coloured one: "success" (green), "danger" (red) or "primary" (blue).
pub fn styled(text: &str, data: &str, style: &str) -> Value {
    json!({ "text": text, "callback_data": data, "style": style })
}

/// A button that only says how it ended, and does nothing.
pub fn settled(text: &str) -> Value {
    json!({ "text": text, "disabled": {} })
}

pub fn keyboard(rows: Vec<Vec<Value>>) -> Value {
    let rows: Vec<Vec<Value>> = rows.into_iter().filter(|r| !r.is_empty()).collect();
    json!({ "inline_keyboard": rows })
}

pub fn state_icon(s: CardState) -> &'static str {
    match s {
        CardState::Inbox => "💡",
        CardState::Ready => "📝",
        CardState::Queued => "⏭",
        CardState::Running => "🏃",
        CardState::Verifying => "🔎",
        CardState::Review => "👀",
        CardState::InDev => "🧪",
        CardState::Done => "✅",
        CardState::Blocked => "⛔",
    }
}

pub fn state_name(l: L, s: CardState) -> &'static str {
    match s {
        CardState::Inbox => l.t("Backlog", "Backlog"),
        CardState::Ready => l.t("Ready", "Pronto"),
        CardState::Queued => l.t("Run all's queue", "Fila do Run all"),
        CardState::Running => l.t("Running", "Rodando"),
        CardState::Verifying => l.t("Verifying", "Verificando"),
        CardState::Review => l.t("Review", "Revisão"),
        CardState::InDev => l.t("In dev", "Em dev"),
        CardState::Done => l.t("Done", "Concluído"),
        CardState::Blocked => l.t("Blocked", "Bloqueado"),
    }
}

pub fn run_icon(s: RunState) -> &'static str {
    match s {
        RunState::Starting | RunState::Running => "🏃",
        RunState::Verifying => "🔎",
        RunState::Done => "✅",
        RunState::Failed => "❌",
        RunState::Stopped => "⏹",
        _ => "⚠️",
    }
}

pub fn run_state_name(l: L, s: RunState) -> &'static str {
    match s {
        RunState::Starting => l.t("starting", "iniciando"),
        RunState::Running => l.t("working", "trabalhando"),
        RunState::Verifying => l.t("being verified", "em verificação"),
        RunState::Done => l.t("done", "concluída"),
        RunState::Failed => l.t("failed", "falhou"),
        RunState::Stopped => l.t("stopped", "parada"),
        _ => l.t("interrupted", "interrompida"),
    }
}

pub fn minutes(ms: u64) -> String {
    let m = ms / 60_000;
    if m >= 60 { format!("{}h{:02}", m / 60, m % 60) } else { format!("{}min", m.max(1)) }
}

/// The card's line in a list: icon, number, title.
pub fn card_line(c: &Card) -> String {
    format!("{} <b>#{}</b> {}", state_icon(c.state), c.id, esc(&clip(&c.title, 80)))
}

/// A question as it reaches you: where it comes from, the question, its context folded away, the
/// options with the recommendation marked, and until when the run waits.
pub fn question(l: L, root: &Path, card: &Card, q: &Question, waits_until: Option<u64>) -> String {
    let who = if q.run.is_some() { l.t("A run is asking you", "Uma run está te perguntando") } else { l.t("Open question", "Pergunta em aberto") };
    let mut s = format!("❓ <b>{who}</b> · {} · {}\n\n<b>{}</b>", esc(&repo_name(root)), card_line(card), esc(q.text.trim()));
    if let Some(ctx) = q.context.as_deref().filter(|c| !c.trim().is_empty()) {
        s.push('\n');
        s.push_str(&quote(ctx, true));
    }
    s.push('\n');
    for (i, o) in q.options.iter().enumerate() {
        let star = if q.recommended == Some(i) { format!(" ⭐ <i>{}</i>", l.t("recommended", "recomendada")) } else { String::new() };
        s.push_str(&format!("\n{}. {}{star}", i + 1, esc(o.trim())));
    }
    if let Some(t) = waits_until {
        s.push_str(&format!(
            "\n\n⏳ {} {}",
            l.t("Goes with the recommendation", "Segue com a recomendação"),
            when(t, l.t("soon", "em breve"))
        ));
    }
    s
}

/// The buttons of an open question: one per option (the recommended one blue), then a free answer.
pub fn question_keys(l: L, q: &Question, token: impl Fn(Option<usize>) -> String) -> Value {
    let mut rows: Vec<Vec<Value>> = q
        .options
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let label = clip(&format!("{}. {}", i + 1, o.trim()), 60);
            if q.recommended == Some(i) { vec![styled(&format!("⭐ {label}"), &token(Some(i)), "primary")] } else { vec![button(&label, &token(Some(i)))] }
        })
        .collect();
    rows.push(vec![button(l.t("✍️ Another answer", "✍️ Outra resposta"), &token(None))]);
    keyboard(rows)
}

/// What a question became, in place of its buttons.
pub fn question_settled(l: L, answer: &str, auto: bool, by_bot: bool) -> Value {
    let label = if auto {
        format!("🤖 {} {}", l.t("Taken for you:", "Decidido por você:"), clip(answer, 40))
    } else if by_bot {
        format!("✅ {}", clip(answer, 50))
    } else {
        format!("✅ {} {}", l.t("Answered on the Mac:", "Respondida no Mac:"), clip(answer, 36))
    };
    keyboard(vec![vec![settled(&label)]])
}

/// A permission a run asks for: the tool and what it would do, in full.
pub fn approval(l: L, meta: &RunMeta, a: &Approval) -> String {
    let mut s = format!(
        "🔐 <b>{}</b> · {} · <b>#{}</b> {}\n\n<b>{}</b>",
        l.t("Permission", "Permissão"),
        esc(&repo_name(&meta.repo)),
        meta.card,
        esc(&clip(&meta.card_title, 60)),
        esc(&a.tool)
    );
    let detail = if a.detail.trim().is_empty() { a.input.to_string() } else { a.detail.clone() };
    s.push_str(&format!("\n<pre>{}</pre>", esc(&clip(&detail, 1500))));
    if !a.rule.is_empty() {
        s.push_str(&format!("\n{} <code>{}</code>", l.t("“Always” adds the rule", "“Sempre” adiciona a regra"), esc(&a.rule)));
    }
    s.push_str(&format!("\n\n{} {}", l.t("Asked", "Pedida"), when(a.asked_at, l.t("just now", "agora"))));
    s
}

pub fn approval_keys(l: L, token: impl Fn(&str) -> String) -> Value {
    keyboard(vec![
        vec![styled(l.t("✅ Allow once", "✅ Permitir uma vez"), &token("once"), "success"), styled(l.t("⛔ Deny", "⛔ Negar"), &token("deny"), "danger")],
        vec![button(l.t("For this run", "Nesta run"), &token("run")), button(l.t("Always here", "Sempre neste repo"), &token("always"))],
    ])
}

pub fn decision_label(l: L, d: &str) -> String {
    match d {
        "once" => l.t("✅ Allowed once", "✅ Permitido uma vez").into(),
        "run" => l.t("✅ Allowed for this run", "✅ Permitido nesta run").into(),
        "always" => l.t("✅ Always allowed here", "✅ Sempre permitido neste repo").into(),
        "deny" => l.t("⛔ Denied", "⛔ Negado").into(),
        _ => l.t("✓ Decided on the Mac", "✓ Decidido no Mac").into(),
    }
}

/// A card in full: state, lane, summary folded away, open questions and its latest run.
pub fn card(l: L, root: &Path, c: &Card, run: Option<&RunMeta>) -> String {
    let mut s = format!("{}\n{} · {}", card_line(c), esc(&repo_name(root)), state_name(l, c.state));
    if let Some(lane) = c.lane.as_deref().filter(|x| !x.is_empty()) {
        s.push_str(&format!(" · <code>{}</code>", esc(lane)));
    }
    if !c.tags.is_empty() {
        s.push_str(&format!("\n🏷 {}", esc(&c.tags.join(", "))));
    }
    let about = c.summary.as_deref().filter(|x| !x.trim().is_empty()).unwrap_or(&c.body);
    if !about.trim().is_empty() {
        s.push('\n');
        s.push_str(&quote(about, true));
    }
    let open = c.questions.iter().filter(|q| q.answer.is_none()).count();
    if open > 0 {
        s.push_str(&format!("\n❓ {open} {}", l.t("open question(s)", "pergunta(s) em aberto")));
    }
    if let Some(r) = run {
        s.push_str(&format!("\n\n{} {} {}", run_icon(r.state), l.t("Latest run:", "Última run:"), run_state_name(l, r.state)));
        s.push_str(&run_numbers(r));
    }
    s
}

/// Time, turns and cost, when known.
pub fn run_numbers(r: &RunMeta) -> String {
    let mut parts = Vec::new();
    if let Some(d) = r.duration_ms {
        parts.push(minutes(d));
    } else if r.state.is_live() {
        parts.push(minutes(pit_core::time::now_secs().saturating_sub(r.started_at) * 1000));
    }
    if let Some(t) = r.turns {
        parts.push(format!("{t} turns"));
    }
    if let Some(c) = r.cost_usd {
        parts.push(format!("${c:.2}"));
    }
    if parts.is_empty() { String::new() } else { format!(" · {}", parts.join(" · ")) }
}

/// A run that ended: how, and what the handoff says.
pub fn run_ended(l: L, r: &RunMeta) -> String {
    let mut s = format!(
        "{} <b>{}</b> {} · {} · <b>#{}</b> {}{}",
        run_icon(r.state),
        l.t("Run", "Run"),
        run_state_name(l, r.state),
        esc(&repo_name(&r.repo)),
        r.card,
        esc(&clip(&r.card_title, 60)),
        run_numbers(r)
    );
    if let Some(e) = r.error.as_deref().filter(|e| !e.trim().is_empty()) {
        s.push_str(&format!("\n<pre>{}</pre>", esc(&clip(e, 800))));
    }
    if let Some(summary) = r.handoff.as_ref().and_then(|h| h.get("summary")).and_then(Value::as_str) {
        s.push('\n');
        s.push_str(&quote(summary, true));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_is_escaped_and_long_text_cut() {
        assert_eq!(esc("a<b>&c"), "a&lt;b&gt;&amp;c");
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(clip("  ab ", 4), "ab");
    }

    #[test]
    fn the_recommended_option_is_blue_and_a_free_answer_follows() {
        let q: Question = serde_json::from_value(json!({ "id": 1, "text": "Which?", "options": ["A", "B"], "recommended": 1 })).unwrap();
        let k = question_keys(L { pt: false }, &q, |i| format!("t{i:?}"));
        let rows = k["inline_keyboard"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1][0]["style"], "primary");
        assert!(rows[0][0].get("style").is_none());
        assert_eq!(rows[2][0]["callback_data"], "tNone");
    }
}
