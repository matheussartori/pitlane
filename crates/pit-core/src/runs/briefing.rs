//! What a card's agent is told before it starts: the rules, the handoff it ends with, and the briefing.

use super::*;

/// Added to a run's rules when the repository turns the browser on (`[run] browser`).
pub const BROWSER_RULES: &str = "\n\nYou have a headless browser (the browser tools). When your change shows on a page \
(a web app, a component, a style), open it there, take a screenshot of the result (browser_take_screenshot), and \
fix what looks wrong before you finish; the person sees every screenshot in the run. If the app needs a dev server, \
start it in the background and stop it when you are done. Screenshot nothing else: no secrets, no pages outside \
this project.";

/// The JSON Schema every run ends with. It feeds the review, and its questions go to the Inbox.
pub fn handoff_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "status": { "type": "string", "enum": ["done", "partial", "blocked"],
                "description": "done: everything the card asks for is finished and committed, every phase or stage of it. partial: progress committed, more is needed; this includes finishing only some of the phases or stages the spec or its decisions lay out, and ending on something the person must approve (a proposal, a concept, a plan) before the rest is built. blocked: cannot continue without an answer." },
            "summary": { "type": "string", "description": "What changed and why, in two or three sentences." },
            "cards": { "type": "array", "description": "Only when the briefing gives this session several cards: one entry per card, the first one included, each with its own outcome. The status above is then done when every card is done, partial when some are, blocked when none is.",
                "items": { "type": "object", "properties": {
                    "card": { "type": "integer" },
                    "status": { "type": "string", "enum": ["done", "partial", "blocked"] },
                    "summary": { "type": "string", "description": "What changed for this card, in one or two sentences; what stops it, when blocked." },
                    "left": { "type": "array", "items": { "type": "string" }, "description": "Only with partial: what this card still needs." } },
                    "required": ["card", "status", "summary"] } },
            "files_changed": { "type": "array", "items": { "type": "string" } },
            "commits": { "type": "array", "items": { "type": "string" }, "description": "Short shas with their subject." },
            "tests": { "type": "object", "properties": {
                "command": { "type": "string" }, "passed": { "type": "boolean" }, "notes": { "type": "string" } } },
            "left": { "type": "array", "items": { "type": "string" },
                "description": "Only with status partial: what this card's spec still needs, for the next session on it. Never process steps (merging, pushing, removing worktrees or branches, running the batch's gate, deploying): Pitlane and the person already decided those." },
            "suggestions": { "type": "array", "description": "Work you noticed that is outside this card's spec and worth doing: a bug nearby, a follow-up feature, a missing test or asset. Not process steps (merge, push, gate, cleanup, commit something) and not what the card asked for. The person may turn each into a card that another session works from alone.",
                "items": { "type": "object", "properties": {
                    "title": { "type": "string", "description": "A card title, short." },
                    "body": { "type": "string", "description": "The card's spec, complete on its own: what to do and why, where in the code (files, functions), what you found, and how to verify it." } },
                    "required": ["title", "body"] } },
            "questions": { "type": "array", "description": "Only with status blocked (or a card of several that is), and only for a big call the spec and decisions do not settle: every such question at once, each with options and the one you recommend. Anything smaller you decide and record with the note tool.",
                "items": { "type": "object", "properties": {
                    "card": { "type": "integer", "description": "The card it is about, when this session has several." },
                    "text": { "type": "string" },
                    "options": { "type": "array", "items": { "type": "string" } },
                    "recommended": { "type": "integer" },
                    "context": { "type": "string", "description": "One to three sentences so the person can answer without opening the card: what part of the work this is about, what you found, and what each option changes." },
                    "images": { "type": "array", "items": { "type": "string" }, "description": IMAGES } }, "required": ["text", "context"] } },
            "check": { "type": "object", "description": "Only with status partial, and only when the next stage builds on something you made that only the person can judge (a proposal or concept to approve, a model, art, a look, how it feels): one question asking them to look at it before the card goes on, with options (go on as it is, or what to redo) and the one you recommend. The card waits for the answer, and your session hears it. Never for what tests, screenshots you checked yourself or the judge settle.",
                "properties": {
                    "text": { "type": "string", "description": "The question, short: what to look at and whether it is good enough to build on." },
                    "options": { "type": "array", "items": { "type": "string" } },
                    "recommended": { "type": "integer" },
                    "context": { "type": "string", "description": "What you changed and what to judge, in one to three sentences." },
                    "images": { "type": "array", "items": { "type": "string" }, "description": IMAGES } },
                "required": ["text", "context"] }
        },
        "required": ["status", "summary"]
    })
}

/// A handoff question's `images`.
const IMAGES: &str = "Absolute paths of the images to look at to answer (renders, screenshots, before/after sheets). \
Pitlane shows them with the question, so the text need not say which files to open.";

/// Fixed rules for every run: the same bytes each time, so the prompt cache holds.
pub const RULES: &str = "You are running inside Pitlane, on one card, in a git worktree made for it. \
Work only inside the current directory and the related repositories' worktrees the briefing lists, if any. Commit your work on the current branch with clear messages; \
never push, never switch branches, never create branches or worktrees (in any repository; Pitlane makes \
them), and merge only when Pitlane asks you to bring a branch in. The project context in the briefing, written by the \
person, overrides these git rules where it says otherwise (what to push, deploy or merge, and where). Read the card's spec and decisions before you start. \
The person answered the analysis's questions and pressed Run; they may be watching or away, and the run must never \
stall. Decide how to do the work yourself (worktrees, branches, commits, tests, file layout, naming, what to measure, \
small calls on scope) from the spec, the decisions and the code: take the option you would have recommended and \
record the choice and why with the note tool, so the review can see it. When you reach a call that is the person's \
(behaviour they will see, where scope ends, a choice between real alternatives) and the spec and decisions do not \
settle it, use the ask tool instead of picking silently, with options and the one you recommend: it brings their \
answer when they are here, and tells you to go with your recommendation when they are away. Ask rarely and one call \
at a time, since the tool waits for the answer. Set costly on a call that would be costly to \
undo (a different product behaviour, deleting or migrating data, a public API or schema change, spending money). \
Report status \"blocked\" only when the work cannot go on, or the ask tool tells you to; finish everything that does \
not depend on it first, then put every question still open in the handoff, each with options and the one you \
recommend, unless the ask tool says it is already on the card. \
As you learn something the next session on this \
card would need (where the code is, a choice you made and why, what is left), add it with the note tool, short and \
one finding per note. \
The person follows how far you are: call the progress tool once you know what there is to do, then at the end of each \
big step, no more than once every couple of minutes, and always in the same message as your next tool call, so it takes \
no step of its own. \
Other sessions work on this computer at the same time, so be quick and light. While you work, run only the tests that \
cover what you changed (by file or by name); run the whole suite, the type check and the build at most once, after the \
last change, and one heavy command at a time. Give a slow command a timeout long enough to end and wait for it in the \
foreground: never a sleep, never a loop that polls. Never run again a check whose code did not change since. Read the \
files you need together, in one command. Stop each server, watcher and browser you started as soon as you are done \
with it. End every run with the structured handoff.";

/// The project's decisions for a session on `card`: every one while there are few, else the ones
/// nearest the card, with how to find the others (the run's `decisions` tool).
pub fn decisions_section(repo: &Repo, card: &Card) -> String {
    let (d, kept, total) = cards::decisions_for(repo, card, cards::DECISIONS_BUDGET);
    if total == 0 {
        return String::new();
    }
    let mut b = String::from("\n## Project decisions\n\n");
    if kept < total {
        b.push_str(&format!(
            "The {kept} of the project's {total} decisions nearest this card. When a choice touches something earlier cards may have settled, look it up with the decisions tool (words, or an id such as D-12).\n\n"
        ));
    }
    if !d.is_empty() {
        b.push_str(&d);
        b.push('\n');
    }
    b
}

/// The first message of a run: the card, its decisions and the repository's decisions file.
pub fn briefing(repo: &Repo, card: &Card) -> String {
    let mut b = card_context(repo, card);
    b.push_str("\nWhen you finish, end with the handoff.\n");
    b
}

/// The first message of a run that works several cards, in the order given.
pub fn group_briefing(repo: &Repo, cards: &[Card]) -> String {
    let Some(first) = cards.first().filter(|_| cards.len() > 1) else {
        return cards.first().map(|c| briefing(repo, c)).unwrap_or_default();
    };
    let ids: Vec<String> = cards.iter().map(|c| format!("#{}", c.id)).collect();
    let mut b = format!(
        "# This session works {} cards: {}\n\nThey are small or change the same code, so one session, one branch and one review carry them all. \
         Read them all first, then work them in this order, reusing what you learned for one in the next. Commit each card on its own \
         (`#<card>` in the message) before the next begins. Run the heavy checks once, after the last card. A card you cannot finish holds \
         nothing back: take out whatever of it would break the branch, say why in its entry, and go on with the next. The note tool takes \
         the `card` a note is about. The handoff has one entry per card in `cards`.\n\n",
        cards.len(),
        ids.join(", ")
    );
    b.push_str(&cards.iter().map(|c| card_spec(repo, c)).collect::<Vec<_>>().join("\n"));
    b.push_str(&project_part(repo, first));
    b.push_str("\nWhen you finish, end with the handoff.\n");
    b
}

/// What a session reads about a card (its spec, its decisions, its notes, the project's
/// decisions), without the run's closing line: for the sessions that only read it (the analyst).
pub fn card_context(repo: &Repo, card: &Card) -> String {
    card_spec(repo, card) + &project_part(repo, card)
}

/// The card itself: its spec, its decisions and its notes.
fn card_spec(repo: &Repo, card: &Card) -> String {
    let mut b = format!("# Card #{}: {}\n\n", card.id, card.title);
    if card.body.trim().is_empty() {
        b.push_str("(No spec beyond the title. Keep the change small and say what you assumed.)\n");
    } else {
        b.push_str(card.body.trim());
        b.push('\n');
    }
    let images: Vec<String> = cards::context_images(repo, card).into_iter().map(|(_, n)| n).collect();
    if !images.is_empty() {
        b.push_str(&format!(
            "\n## Images\n\nThe {} of this card come with this message, in this order: {}. The card's own are part of the spec; those under notes/ came with a note, as context.\n",
            if images.len() == 1 { "image".to_owned() } else { format!("{} images", images.len()) },
            images.join(", ")
        ));
    }
    let answered: Vec<_> = card.questions.iter().filter(|q| q.answer.is_some()).collect();
    if !answered.is_empty() {
        b.push_str("\n## Decisions on this card\n\n");
        for q in answered {
            b.push_str(&format!(
                "- {}: {}{}\n",
                q.text,
                q.answer.as_deref().unwrap_or_default(),
                q.decision.as_deref().map(|d| format!(" ({d})")).unwrap_or_default()
            ));
        }
    }
    if !card.notes.is_empty() {
        b.push_str("\n## Notes on this card\n\n");
        for n in &card.notes {
            let with = if n.images.is_empty() { String::new() } else { format!(" [images: {}]", n.images.iter().map(|f| format!("notes/{f}")).collect::<Vec<_>>().join(", ")) };
            b.push_str(&format!("- {} ({}): {}{with}\n", n.by, n.at, n.text.trim().replace('\n', "\n  ")));
        }
    }
    b
}

/// What holds for every card of the project: its context, and its decisions nearest this card.
fn project_part(repo: &Repo, card: &Card) -> String {
    let mut b = String::new();
    let ctx = cards::project_context(repo);
    if !ctx.is_empty() {
        b.push_str("\n## Project context\n\nWritten by the person for every card of this project. It holds for this card too, and where it says otherwise it overrides the general rules on pushing, merging and deploying.\n\n");
        b.push_str(&ctx);
        b.push('\n');
    }
    b.push_str(&decisions_section(repo, card));
    b
}
