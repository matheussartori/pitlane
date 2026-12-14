//! Answers to a card's questions, and the decisions they become in `decisions.md`.

use super::*;

/// Records an answer on the card and as a numbered decision. `answer` may be an option's
/// number (1-based), an option's text or free text.
pub fn answer(repo: &Repo, id: u32, question: u32, answer: &str) -> Result<Answered> {
    answer_as(repo, id, question, answer, false)
}

/// `answer`, saying whether it is the agent's recommendation taken because nobody answered
/// (`auto`): the decision then says so, and the card can still be answered again.
pub fn answer_as(repo: &Repo, id: u32, question: u32, answer: &str, auto: bool) -> Result<Answered> {
    let answer = answer.trim();
    if answer.is_empty() {
        bail!("the answer is empty");
    }
    let _lock = Lock::take(repo)?;
    let mut card = get(repo, id)?;
    let q = card
        .questions
        .iter_mut()
        .find(|q| q.id == question)
        .with_context(|| format!("card #{id} has no question {question}"))?;
    if !q.is_open() {
        bail!("question {question} on card #{id} is already answered");
    }
    let text = chosen(q, answer);
    let now_s = now_secs();
    let now = timestamp(now_s);
    let decision = next_decision_id(repo)?;
    let question_text = q.text.clone();
    q.answer = Some(text.clone());
    q.answered_at = Some(now.clone());
    q.decision = Some(decision.clone());
    q.auto = auto;
    let text = if auto { format!("{text} (the agent's recommendation; nobody was there to answer)") } else { text };
    card.updated = now;
    // Every question answered: the card is ready, unless someone already moved it on.
    if card.state == CardState::Inbox && card.open_questions() == 0 {
        card.state = CardState::Ready;
    }
    // The card first, then the decision: a card that could not be written leaves no decision
    // behind (a retry would add a second one), and a decision that could not be written puts
    // the card back as it was, still asking.
    let before = get(repo, id)?;
    write(&card)?;
    if let Err(e) = append_decision(repo, &decision, &question_text, &text, id, &card.title, &local_day(now_s)) {
        let _ = write(&before);
        return Err(e);
    }
    Ok(Answered { card, decision })
}

/// What an answer says: one of the question's options word for word (what the app sends, so an
/// option that reads "2" is that option and never "the second one"), else its 1-based number
/// (the CLI's `pit card answer 3 1 2`), else the person's own words.
fn chosen(q: &Question, answer: &str) -> String {
    if let Some(o) = q.options.iter().find(|o| o.as_str() == answer) {
        return o.clone();
    }
    match answer.parse::<usize>() {
        Ok(n) if n >= 1 && n <= q.options.len() => q.options[n - 1].clone(),
        _ => answer.to_owned(),
    }
}

/// Chooses again on an answered question: the card and its decision (same `D-xx`) take the new
/// answer, and the decisions file keeps a line saying what it was before.
pub fn reanswer(repo: &Repo, id: u32, question: u32, answer: &str) -> Result<Answered> {
    let answer = answer.trim();
    if answer.is_empty() {
        bail!("the answer is empty");
    }
    let _lock = Lock::take(repo)?;
    let mut card = get(repo, id)?;
    let title = card.title.clone();
    let q = card
        .questions
        .iter_mut()
        .find(|q| q.id == question)
        .with_context(|| format!("card #{id} has no question {question}"))?;
    let Some(old) = q.answer.clone() else { bail!("question {question} on card #{id} is not answered yet") };
    let text = chosen(q, answer);
    let now_s = now_secs();
    let now = timestamp(now_s);
    if text == old {
        // The same answer on one the agent took for you: now it is yours.
        if q.auto {
            q.auto = false;
            card.updated = now;
            write(&card)?;
        }
        let decision = card.questions.iter().find(|q| q.id == question).and_then(|q| q.decision.clone()).unwrap_or_default();
        return Ok(Answered { decision, card });
    }
    let decision = match q.decision.clone() {
        Some(d) if rewrite_decision(repo, &d, &q.text, &text, &old, id, &title, &local_day(now_s))? => d,
        _ => {
            let d = next_decision_id(repo)?;
            append_decision(repo, &d, &q.text, &text, id, &title, &local_day(now_s))?;
            d
        }
    };
    q.answer = Some(text);
    q.answered_at = Some(now.clone());
    q.decision = Some(decision.clone());
    q.auto = false;
    card.updated = now;
    write(&card)?;
    Ok(Answered { card, decision })
}

/// Replaces the body of `## {id}: …` in the decisions file. False when the entry is not there.
#[allow(clippy::too_many_arguments)]
pub(super) fn rewrite_decision(repo: &Repo, id: &str, question: &str, answer: &str, old: &str, card: u32, title: &str, day: &str) -> Result<bool> {
    let path = decisions_path(repo);
    let Some(text) = crate::fsutil::read_optional(&path)? else { return Ok(false) };
    let head = format!("## {id}:");
    // Offsets from the lines as they are (`\n` or `\r\n`), so the splice lands on the heading.
    let Some(start) = text
        .split_inclusive('\n')
        .scan(0usize, |at, l| {
            let here = *at;
            *at += l.len();
            Some((here, l))
        })
        .find(|(_, l)| l.starts_with(&head))
        .map(|(at, _)| at)
    else {
        return Ok(false);
    };
    let rest = &text[start..];
    let end = rest
        .match_indices("\n## ")
        .next()
        .map(|(i, _)| start + i + 1)
        .unwrap_or(text.len());
    let (question, answer, old, title) = (one_line(question), entry_body(answer), one_line(old), one_line(title));
    let entry = format!("## {id}: {question}\n\n{answer}\n\nFrom card #{card} ({title}), {day}; changed from: {old}\n");
    let mut out = String::with_capacity(text.len() + 64);
    out.push_str(&text[..start]);
    out.push_str(&entry);
    if end < text.len() {
        out.push('\n');
        out.push_str(&text[end..]);
    }
    atomic_write(&path, &out)?;
    Ok(true)
}

pub(super) fn next_decision_id(repo: &Repo) -> Result<String> {
    let text = crate::fsutil::read_optional(&decisions_path(repo))?.unwrap_or_default();
    let max = text
        .lines()
        .filter_map(|l| l.strip_prefix("## D-"))
        .filter_map(|r| r.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    Ok(format!("D-{:02}", max + 1))
}

pub(super) fn append_decision(repo: &Repo, id: &str, question: &str, answer: &str, card: u32, title: &str, day: &str) -> Result<()> {
    let path = decisions_path(repo);
    let mut text = crate::fsutil::read_optional(&path)?.unwrap_or_else(|| {
        "# Decisions\n\nAnswers given while specifying cards. Agents read these before working.\n".to_owned()
    });
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let (question, answer, title) = (one_line(question), entry_body(answer), one_line(title));
    text.push_str(&format!("\n## {id}: {question}\n\n{answer}\n\nFrom card #{card} ({title}), {day}.\n"));
    atomic_write(&path, &text)
}

/// Text that goes on an entry's one line (its heading, the card's title): a question or title
/// with line breaks in it could otherwise start an entry of its own.
pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// An entry's answer: kept as written, except that a line starting with `#` is escaped, so the
/// answer never opens a heading (a forged `## D-xx` entry) in the decisions file.
pub(super) fn entry_body(text: &str) -> String {
    text.trim()
        .lines()
        .map(|l| if l.trim_start().starts_with('#') { format!("\\{}", l.trim_start()) } else { l.to_owned() })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Above this many bytes, a session's briefing holds only the decisions nearest its card; the
/// rest stay one search away (the run's `decisions` tool). Below it, every decision goes in.
pub const DECISIONS_BUDGET: usize = 24_000;

/// One `## D-xx:` entry of the decisions file: its id, the card it came from and its text.
#[derive(Debug, Clone, PartialEq)]
pub struct DecisionEntry {
    pub id: String,
    pub card: Option<u32>,
    /// The card's title as the entry names it.
    pub title: String,
    pub text: String,
}

/// The entries of a decisions file, in order.
pub fn decision_entries(text: &str) -> Vec<DecisionEntry> {
    let mut out: Vec<DecisionEntry> = Vec::new();
    for line in text.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("## ")
            && rest.starts_with("D-")
        {
            let id = rest.split(':').next().unwrap_or("").trim().to_owned();
            out.push(DecisionEntry { id, card: None, title: String::new(), text: String::new() });
        }
        if let Some(e) = out.last_mut() {
            e.text.push_str(line);
        }
    }
    for e in &mut out {
        if let Some(from) = e.text.rfind("From card #") {
            let rest = &e.text[from + "From card #".len()..];
            e.card = rest.split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse().ok());
            if let (Some(a), Some(b)) = (rest.find('('), rest.rfind(')')) && a < b {
                e.title = rest[a + 1..b].to_owned();
            }
        }
        let t = e.text.trim_end().to_owned();
        e.text = t;
    }
    out
}

/// Words worth matching on: lowercase, three letters or more (HUD, SMG), no bare numbers, without
/// the most common ones.
fn match_words(text: &str) -> std::collections::BTreeSet<String> {
    const COMMON: &[&str] = &[
        "the", "and", "for", "not", "are", "but", "you", "its", "que", "com", "uma", "por", "não", "nao", "dos", "das", "nos", "nas", "ele", "ela", "sem", "mas", "seu", "sua",
        "that", "this", "with", "from", "when", "what", "which", "have", "should", "would", "there", "their", "them", "then",
        "than", "into", "only", "also", "each", "every", "card", "cards", "keep", "make", "like", "does", "done", "will",
        "para", "como", "quando", "porque", "sobre", "fazer", "isso", "isto", "esse", "essa", "este", "esta", "deve", "pode",
        "seja", "entre", "depois", "antes", "mais", "menos", "muito", "ainda", "também", "todo", "toda", "todos", "cada",
        "mesmo", "mesma", "outro", "outra", "agora", "fica", "ficar", "onde", "nada", "tudo", "assim", "pelo", "pela",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 3 && !w.chars().all(|c| c.is_ascii_digit()) && !COMMON.contains(&w.as_str()))
        .collect()
}

/// The product a title names before its colon ("SIEGE PROTOCOL: …"), lowercase.
fn title_head(title: &str) -> Option<String> {
    title.split_once(':').map(|(h, _)| h.trim().to_lowercase()).filter(|h| !h.is_empty())
}

/// The project's decisions for a session on `card`: all of them while the file is small, else
/// the ones nearest the card within `budget` bytes (its own, those of the cards it builds on,
/// joins or shares a lane with, then the ones that share the most words with its title and
/// spec). Answers the text, how many it holds and how many there are.
pub fn decisions_for(repo: &Repo, card: &Card, budget: usize) -> (String, usize, usize) {
    let text = crate::fsutil::read_optional(&decisions_path(repo)).ok().flatten().unwrap_or_default();
    let all = decision_entries(&text);
    if text.len() <= budget {
        return (if all.is_empty() { String::new() } else { text.trim().to_owned() }, all.len(), all.len());
    }
    let mut near: Vec<u32> = vec![card.id];
    near.extend(card.after.iter().copied());
    near.extend(card.joins);
    if let Some(lane) = &card.lane
        && let Ok((cards, _)) = list(repo)
    {
        near.extend(cards.iter().filter(|c| c.lane.as_deref() == Some(lane)).map(|c| c.id));
    }
    let mine = match_words(&format!("{} {}", card.title, card.body));
    let head = title_head(&card.title);
    let mut scored: Vec<(usize, usize)> = all
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            if e.card.is_some_and(|c| near.contains(&c)) {
                return Some((i, 1_000));
            }
            let shared = match_words(&e.text).intersection(&mine).count();
            let product = head.is_some() && title_head(&e.title) == head;
            let score = shared * 2 + usize::from(product) * 3;
            (shared >= 3 || (product && shared >= 2)).then_some((i, score))
        })
        .collect();
    // Best first; among equals the newer decision, which may have changed an older one.
    scored.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.cmp(&a.0)));
    let mut kept: Vec<usize> = Vec::new();
    let mut used = 0;
    for (i, _) in scored {
        let n = all[i].text.len() + 2;
        if used + n > budget {
            continue;
        }
        used += n;
        kept.push(i);
    }
    kept.sort();
    let out = kept.iter().map(|i| all[*i].text.as_str()).collect::<Vec<_>>().join("\n\n");
    (out, kept.len(), all.len())
}

/// The decisions that answer `query`: an id (`D-12`) gives that one; words give the entries that
/// share the most of them, newest first among equals, at most `limit`.
pub fn search_decisions(repo: &Repo, query: &str, limit: usize) -> Vec<DecisionEntry> {
    let text = crate::fsutil::read_optional(&decisions_path(repo)).ok().flatten().unwrap_or_default();
    let all = decision_entries(&text);
    let q = query.trim();
    if let Some(e) = all.iter().find(|e| e.id.eq_ignore_ascii_case(q)) {
        return vec![e.clone()];
    }
    let words = match_words(q);
    let mut scored: Vec<(usize, &DecisionEntry)> = all
        .iter()
        .rev()
        .map(|e| (match_words(&e.text).intersection(&words).count(), e))
        .filter(|(n, _)| *n > 0)
        .collect();
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    scored.into_iter().take(limit).map(|(_, e)| e.clone()).collect()
}
