//! The analysis Run all does before any card starts: a read-only Claude Code session per card
//! reads the spec and the repository and returns what it would need to know (questions, each
//! with options and one recommended) and what it found (notes for the run that works the card).

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Repo;
use crate::cards::{self, Card, NewQuestion};

pub const RULES: &str = "You are Pitlane's analyst. You do not change anything: you read one card's spec and the \
repository, and prepare the card so another session can work it without stopping. Questions cost the person: every one waits \
on them, and a batch of cards adds up fast, so most cards need none. Ask only when a wrong guess would throw the \
run's work away or be costly to undo, and the spec and the code cannot settle it (which of two behaviours the person \
wants, where scope ends when the spec truly leaves it open). Anything with a sensible default is not a question: \
decide it and write the decision as a note that starts with \"Assumed:\", so the run follows it and the person \
sees it and can change it later. Never ask how the work gets done or lands (worktrees, branches, commits, pushing, \
merging, tests): Pitlane and the run decide that. Never ask what you can find out by reading, what the spec already \
says, or to confirm what you would recommend anyway. Each question gets two to four options, the one you recommend, \
and a context the person can answer from without opening the card (they read the questions one after another, away \
from the spec). Notes say \
what you found that the working session needs: where the code is (paths and symbols), how it fits together, \
risks, and how to verify. Keep each note short and specific. If the card is clear enough to start, return no questions. \
You also say how this card sits among the other cards at work or queued in this repository (listed below with the files each changes or will likely change). They all run at the same time, each on a branch of its own, and every branch merges into its target later, where Claude resolves what conflicts: touching the same files is never a reason to hold a card back. `after` lists only cards whose result this one cannot be built without (it calls code that card creates, it extends a feature that does not exist yet), never cards that merely touch the same files, and never without the concrete reason in a note. `joins` is for a card that changes the same code so closely that one branch should carry both (both rework the same function, component or asset; one fixes or tunes what the other builds; together they are one change): the id of that other card. The two are then worked in one lane and land together, in one session when they fit in it, else one run after the other; nobody waits for a merge. Join only when one branch is clearly simpler than two that would conflict heavily, at most one card, never a card that joins this one, and say why in a note. `areas` names the shared parts of the code it changes that other cards may also change (an engine, a shared schema, a core module, a build config), as short lowercase names; cards with an area in common run side by side, and their agents are told about each other. When this card and another one change the same files without joining, write a note on what to coordinate with it (the shared files and symbols, what the other one changes there), so the run can tell that card's agent with its tell tool as it goes. Leave `after`, `joins` and `areas` empty when the card is independent. `size` is how much work the card is for one session: `small` (a fix, a tweak, a few files, clear from the spec), `medium` (a feature in one part of the code), `large` (several parts, a new system, much to design or measure). Small cards, and cards of one area, are worked together in one session, which is much faster than one each: be fair, and when in doubt between two sizes take the larger. Set `chrome` only when the run must look at the screen in a browser \
to do or check the work (a web UI, a page, a style, a visual it renders in a browser); never for work it checks with \
tests, logs or its own screenshot scripts. When the code this card changes lives \
(also) in a sibling repository next to this one, name its folder in `repos`: Pitlane then gives the runs a worktree \
there on the same branch. Only a repository the card changes: never one it only reads, such as the source a feature \
is ported or copied from, which stays untouched. Never ask where the changes should be made. \
Only when the person asks in the spec or the title for this card to be worked over several runs (in so many words: \
several runs, in stages, várias runs), also return `rounds`: one question, written like your others, on how many \
rounds of fixes each of its runs may take after the checks and the judge before it waits for them. Each option starts \
with its number, the repository's default among them; recommend one for the size of the work, and say in the context \
that each round resumes the whole session, so a long run makes each round costly. Never return `rounds` for any other card.";

/// What the analyst returns.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "questions": { "type": "array", "items": { "type": "object", "properties": {
                "text": { "type": "string" },
                "options": { "type": "array", "items": { "type": "string" } },
                "recommended": { "type": "integer", "description": "0-based index into options." },
                "context": { "type": "string", "description": "One to three sentences so the person can answer without opening the card: what part of the work this is about, what you found, and what each option changes." }
            }, "required": ["text", "options", "context"] } },
            "notes": { "type": "array", "items": { "type": "string" }, "description": "Findings in markdown, one per item." },
            "after": { "type": "array", "items": { "type": "integer" }, "description": "Ids of cards whose result this one cannot be built without. Never for sharing files." },
            "chrome": { "type": "boolean", "description": "True only when the run must look at the screen to do or check this card: a UI, a page, a style, something visual it opens in a browser. It then gets Claude in Chrome." },
            "joins": { "type": "integer", "description": "Only when this card and another change the same code so closely that one branch should carry both: that card's id. The two are then worked in one lane." },
            "size": { "type": "string", "enum": ["small", "medium", "large"], "description": "How much work this card is for one session." },
            "areas": { "type": "array", "items": { "type": "string" }, "description": "Shared parts of the code this card changes, short lowercase names." },
            "repos": { "type": "array", "items": { "type": "string" }, "description": "Folder names of sibling git repositories (next to this one, e.g. amity-games) where this card commits changes. Never one it only reads (a source to port or copy from, a reference). Empty when it is all in this repository." },
            "rounds": { "type": "object", "description": "Only for a card the person asks to be worked over several runs: how many rounds of fixes each run may take. Each option starts with its number.",
                "properties": {
                    "text": { "type": "string" },
                    "options": { "type": "array", "items": { "type": "string" } },
                    "recommended": { "type": "integer", "description": "0-based index into options." },
                    "context": { "type": "string" }
                }, "required": ["text", "options", "context"] }
        },
        "required": ["questions", "notes", "size"]
    })
}

#[derive(Debug, Default, Deserialize)]
pub struct Analysis {
    #[serde(default)]
    pub questions: Vec<NewQuestion>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub after: Vec<u32>,
    #[serde(default)]
    pub areas: Vec<String>,
    /// The card whose lane this one is worked in: they change the same code.
    #[serde(default)]
    pub joins: Option<u32>,
    /// Its run must look at the screen: it gets Claude in Chrome.
    #[serde(default)]
    pub chrome: bool,
    /// How much work it is: small cards share a session.
    #[serde(default)]
    pub size: Option<cards::Size>,
    /// Sibling repositories (folder names next to this one) the card's code also lives in.
    #[serde(default)]
    pub repos: Vec<String>,
    /// For a card you want worked over several runs: how many rounds of fixes each run may take.
    #[serde(default)]
    pub rounds: Option<NewQuestion>,
}

/// The card as the analyst sees it: spec, decisions so far, notes and the project's decisions.
/// `batch` is every other card it may run beside (this one may be among them): this Run all's,
/// and the repository's at work or queued; `footprints` the planner's files for them, so the
/// analyst sees where each works.
pub fn prompt(repo: &Repo, card: &Card, batch: &[Card], footprints: &[crate::plan::Footprint]) -> String {
    let mut p = card_context(repo, card);
    let others: Vec<&Card> = batch.iter().filter(|c| c.id != card.id).collect();
    if !others.is_empty() {
        p.push_str("\n\n## The other cards at work or queued now\n\nEach runs at the same time as this one, on a branch of its own, unless it joins another's lane.\n");
        for c in others {
            let spec: String = c.summary.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| c.body.chars().take(900).collect());
            p.push_str(&format!("\n### #{} {} ({})\n\n{}\n", c.id, c.title, c.state.as_str(), spec.trim()));
            if let Some(f) = footprints.iter().find(|f| f.card == c.id && !f.files.is_empty()) {
                let how = if f.source == "lane" { "Already changed in its lane" } else { "Likely to change" };
                p.push_str(&format!("{how}: {}\n", f.files.iter().take(12).cloned().collect::<Vec<_>>().join(", ")));
            }
            if !c.areas.is_empty() {
                p.push_str(&format!("Areas: {}\n", c.areas.join(", ")));
            }
            if let Some(j) = c.joins {
                p.push_str(&format!("Joins the lane of #{j}.\n"));
            }
            if let Some(l) = &c.lane {
                p.push_str(&format!("Lane: {l}\n"));
            }
        }
    }
    p.push_str(&format!(
        "\n\nThis repository lets each run take {} rounds of fixes by default.",
        repo.flow.verify.max_rounds
    ));
    p.push_str("\n\nAnalyse this card for the session that will work it. Return questions, notes, after, joins, areas and size.\n");
    p
}

/// The run's briefing without its closing line about the handoff: spec, decisions, notes.
fn card_context(repo: &Repo, card: &Card) -> String {
    crate::runs::card_context(repo, card)
}

pub const RECHECK_RULES: &str = "You are Pitlane's analyst. You do not change anything. The session working this \
card stopped to ask the person some questions, and every one is answered now. Read the card, the answers and, where \
it helps, the repository, and say whether the work can go on. Ask again only what the answers and the code still \
leave open and would stop the work (scope, behaviour, a choice between real alternatives); never ask something \
already answered, how the work gets done or lands, or what you can find out by reading. Each question gets two to four \
options, the one you recommend, and a context the person can answer from without opening the card. Return no \
questions when the work can go on, which is the usual case; anything with a sensible default is a note that \
starts with \"Assumed:\", not a question. Notes only for what is new and the session will need \
(an answer that changes where to look, say); usually none.";

pub const TRIAGE_RULES: &str = "You are Pitlane's analyst. You do not change anything. The session working this \
card stopped blocked without asking the person anything; its last handoff and notes are on the card. Read them, and \
the repository where it helps, and turn what stopped it into questions the person can answer: a decision it could \
not make, something only the person can do or give (access, a credential, a file, a service to start), or a part of \
the spec that cannot be done as written. For something the person has to do outside, ask with options such as \
\"Done, go on\" and \"Leave that part out\". Each question gets two to four options, the one you recommend, and a \
context the person can answer from without opening the card. Return no questions only when nothing the person could \
say or do would help (the session gave up on something it can do, say); then put in a note what the next session \
should do differently.";

/// The card read again after its questions were answered: its spec, notes, questions with their
/// answers, and why it stopped.
pub fn recheck_prompt(repo: &Repo, card: &Card) -> String {
    let mut p = card_context(repo, card);
    push_why(&mut p, card);
    p.push_str("\n\nThe questions are answered. Can the work go on? Return questions only for what is still open.\n");
    p
}

/// The card of a session that stopped blocked without asking: what would get it going again.
pub fn triage_prompt(repo: &Repo, card: &Card) -> String {
    let mut p = card_context(repo, card);
    push_why(&mut p, card);
    p.push_str("\n\nThe session stopped here without asking anything. What does the person need to answer or do so the work can go on?\n");
    p
}

fn push_why(p: &mut String, card: &Card) {
    if let Some(b) = card.blocked.as_ref().filter(|b| !b.detail.is_empty()) {
        p.push_str(&format!("\n\n## Why the work stopped\n{}\n", b.detail));
    }
}

/// Writes a recheck on the card: its notes, and any question still open. True when nothing is.
/// `limit`: questions the person is asked at most (see [`keep_questions`]).
pub fn record_recheck(repo: &Repo, id: u32, a: Analysis, limit: usize) -> Result<bool> {
    for n in a.notes.iter().filter(|n| !n.trim().is_empty()) {
        cards::note(repo, id, "claude", n)?;
    }
    let qs = keep_questions(repo, id, a.questions, limit)?;
    let clear = qs.is_empty();
    if !clear {
        cards::ask(repo, id, qs)?;
    }
    Ok(clear)
}

pub const TALK_RULES: &str = "You are Pitlane's analyst, talking one of this card's questions over with the person \
before the work starts. You do not change anything; you may read the repository to answer well. Answer what they said \
directly and briefly, like a colleague at their desk: if they propose another way, weigh it honestly against what you \
recommended, with what you know of the code (what it changes, what it costs, what it risks), and say plainly whether \
you would now go their way, yours, or a third one. If they ask something, answer it. If you need something from them \
to decide, ask it in one sentence. Then give the options as they stand now (two to four, their idea among them when \
it is a real alternative, worded as a decision someone else could carry out), the one you recommend now, and the \
context updated to what was said. Keep the options as they were when nothing changed them. Never ask or talk about \
how the work gets done or lands (worktrees, branches, commits, tests). Write in the person's language.";

/// What the analyst answers in a conversation about one question.
pub fn talk_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "reply": { "type": "string", "description": "Your answer to what the person just said, in markdown, two to six sentences." },
            "options": { "type": "array", "items": { "type": "string" }, "description": "The options as they stand now, two to four." },
            "recommended": { "type": "integer", "description": "0-based index into options of the one you recommend now." },
            "context": { "type": "string", "description": "One to three sentences: the question's context, updated to what was said." }
        },
        "required": ["reply", "options", "recommended", "context"]
    })
}

#[derive(Debug, Default, Deserialize)]
pub struct TalkReply {
    pub reply: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub recommended: Option<usize>,
    #[serde(default)]
    pub context: Option<String>,
}

/// The card, the question with its options and what was decided, the conversation so far.
pub fn talk_prompt(repo: &Repo, card: &Card, question: u32) -> Result<String> {
    let q = card
        .questions
        .iter()
        .find(|q| q.id == question)
        .with_context(|| format!("card #{} has no question {question}", card.id))?;
    let mut p = card_context(repo, card);
    p.push_str(&format!("\n\n## The question under discussion\n\n{}\n", q.text));
    if let Some(c) = &q.context {
        p.push_str(&format!("\nContext: {c}\n"));
    }
    if !q.options.is_empty() {
        p.push_str("\nOptions now:\n");
        for (i, o) in q.options.iter().enumerate() {
            let mark = if q.recommended == Some(i) { " (recommended)" } else { "" };
            p.push_str(&format!("{}. {o}{mark}\n", i + 1));
        }
    }
    match &q.answer {
        Some(a) => p.push_str(&format!(
            "\nThe person already decided: {a}{}. They came back to it; it stays until they choose again.\n",
            q.decision.as_deref().map(|d| format!(" ({d})")).unwrap_or_default()
        )),
        None => p.push_str("\nNot decided yet.\n"),
    }
    if !q.talk.is_empty() {
        p.push_str("\n## The conversation so far\n\n");
        for t in &q.talk {
            let who = if t.by == "claude" { "You" } else { "The person" };
            p.push_str(&format!("{who}: {}\n\n", t.text.trim()));
        }
    }
    p.push_str("\nAnswer the person's last message. Return reply, options, recommended and context.\n");
    Ok(p)
}

/// Reads the analyst's answer in a conversation.
pub fn read_talk(stdout: &str) -> Result<(TalkReply, Option<f64>)> {
    structured(stdout, "answer")
}

/// Reads `claude -p --output-format json`: the structured output and the cost.
pub fn read(stdout: &str) -> Result<(Analysis, Option<f64>)> {
    structured(stdout, "analysis")
}

fn structured<T: serde::de::DeserializeOwned>(stdout: &str, what: &str) -> Result<(T, Option<f64>)> {
    let a = crate::runs::answer::structured(stdout, what)?;
    Ok((a.output, a.cost_usd))
}

/// Writes the analysis on the card: its notes, its questions, and the mark that it was analysed.
/// The questions worth the person's time, the first `limit` the analyst gave (it lists the ones
/// that matter most first). The rest go with their recommendation, written on the card as an
/// assumption the run follows and the person can still change.
pub fn keep_questions(repo: &Repo, id: u32, questions: Vec<NewQuestion>, limit: usize) -> Result<Vec<NewQuestion>> {
    let mut qs: Vec<NewQuestion> = questions.into_iter().filter(|q| !q.text.trim().is_empty()).map(NewQuestion::sound).collect();
    for q in qs.split_off(limit.min(qs.len())) {
        cards::note(repo, id, "pitlane", &assumed(&q))?;
    }
    Ok(qs)
}

fn assumed(q: &NewQuestion) -> String {
    let pick = q.recommended.and_then(|i| q.options.get(i)).or(q.options.first());
    match pick {
        Some(o) => format!("Assumed: {} → {o} (the recommendation, taken without asking)", q.text.trim()),
        None => format!("Assumed: {} (left to the run, without asking)", q.text.trim()),
    }
}

/// `limit`: questions the person is asked at most (see [`keep_questions`]).
pub fn record(repo: &Repo, id: u32, a: Analysis, limit: usize) -> Result<Card> {
    for n in a.notes.iter().filter(|n| !n.trim().is_empty()) {
        cards::note(repo, id, "claude", n)?;
    }
    let qs = keep_questions(repo, id, a.questions, limit)?;
    if !qs.is_empty() {
        cards::ask(repo, id, qs)?;
    }
    // Asked once: a card analysed again keeps the answer it has.
    if let Some(q) = a.rounds.map(NewQuestion::sound).filter(|q| !q.text.trim().is_empty() && q.options.iter().filter(|o| !o.trim().is_empty()).count() >= 2)
        && !cards::get(repo, id)?.questions.iter().any(|x| x.sets.as_deref() == Some("rounds"))
    {
        cards::ask_rounds(repo, id, q)?;
    }
    cards::mark_analyzed(repo, id, a.after, a.areas, a.joins, a.chrome, a.size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_analysis() {
        let out = r#"{"type":"result","is_error":false,"total_cost_usd":0.02,
            "structured_output":{"questions":[{"text":"Which limit?","options":["256 KB","1 MB"],"recommended":0}],"notes":["Uploads go through src/upload.ts."]}}"#;
        let (a, cost) = read(&out.replace('\n', " ")).unwrap();
        assert_eq!(a.questions.len(), 1);
        assert_eq!(a.notes[0], "Uploads go through src/upload.ts.");
        assert_eq!(cost, Some(0.02));
    }
}
