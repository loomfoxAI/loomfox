//! Drafting a workflow by talking to the lead worker (the CEO, Reed): your messages and its
//! replies, and the draft as it stands, in `companies/{co}/direct/{fox}/` (beside `notes/`, so
//! no worker lists or reads it). Each of your messages is one no-tools call (the same as
//! Generate); the reply says something back, may update the draft, and may ask a few short
//! clarifying questions that the app shows as quick replies.
//!
//! ```text
//! direct/reed/messages.jsonl   {"ts":"…","by":"GOD","text":"Every Monday …"}
//!                                {"ts":"…","by":"reed","text":"Which project?","questions":["Website","Clinic portal"]}
//! direct/reed/draft.toml       the draft (a workflow, not yet saved)
//! direct/reed/saved_as         once Create saved it: the workflow's id
//! ```
//!
//! Any other worker's Direct conversation is kept the same way, without a draft: each of your
//! messages is one no-tools call (its soul and instructions as the system prompt, see
//! [`chat_prompt`]) and its answer is plain text ([`answer_text`]).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fox::GOD;
use crate::workflow::{self, DAYS, Offer, Workflow};

/// The most of the conversation the prompt carries (older turns are left out).
const PROMPT_TURNS: usize = 20;
/// The most a message may be.
pub const MAX_MESSAGE: usize = 4000;
/// The most quick replies a reply offers.
const MAX_QUESTIONS: usize = 3;

/// One message: yours (`by` is GOD) or the worker's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub ts: String,
    pub by: String,
    pub text: String,
    /// Short answers the worker offers, shown as quick replies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<String>,
    /// This reply changed the draft.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drafted: bool,
    /// Files that came with your message, saved in the conversation's `files/` folder (their
    /// full paths, so the prompt can name them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PathBuf>,
    /// The agent that wrote this answer (an agent id), when Loomfox knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The model it was asked to use (`""`: the agent's own default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Which agent and model wrote an answer, as a [`Turn`] keeps them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WrittenBy {
    pub agent: String,
    pub model: String,
}

impl Turn {
    pub fn yours(&self) -> bool {
        self.by == GOD
    }
}

/// The folder of your conversation with `fox`.
pub fn dir(company: &Path, fox: &str) -> PathBuf {
    company.join("direct").join(fox)
}

/// Where files sent in the conversation are kept.
pub fn files_dir(company: &Path, fox: &str) -> PathBuf {
    dir(company, fox).join("files")
}

/// What a turn says in a prompt: its text, then the files that came with it.
fn said(turn: &Turn) -> String {
    let text = turn.text.trim().to_string();
    if turn.files.is_empty() {
        return text;
    }
    let paths: Vec<String> = turn.files.iter().map(|file| file.display().to_string()).collect();
    format!("{text}\n(They attached these files: {})", paths.join(", ")).trim_start().to_string()
}

/// The conversation, oldest first. Lines that don't parse are skipped.
pub fn turns(company: &Path, fox: &str) -> Vec<Turn> {
    let text = crate::read_regular(&dir(company, fox).join("messages.jsonl")).unwrap_or_default();
    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

/// The draft as it stands, if there is one.
pub fn draft(company: &Path, fox: &str) -> Option<Workflow> {
    let folder = dir(company, fox);
    let text = crate::read_regular(&folder.join("draft.toml"))?;
    let draft: Workflow = toml::from_str(&text).ok()?;
    let id = crate::read_regular(&folder.join("saved_as")).map(|id| id.trim().to_string()).unwrap_or_default();
    Some(Workflow { id, ..draft })
}

fn append(company: &Path, fox: &str, turn: &Turn) -> Result<(), String> {
    let folder = dir(company, fox);
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let mut line = serde_json::to_string(turn).map_err(|error| error.to_string())?;
    line.push('\n');
    crate::fs::append_line(&folder.join("messages.jsonl"), line.as_bytes()).map_err(|error| error.to_string())
}

/// Saves `draft` as the conversation's draft.
pub fn save_draft(company: &Path, fox: &str, draft: &Workflow) -> Result<(), String> {
    let folder = dir(company, fox);
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let text = toml::to_string(draft).map_err(|error| error.to_string())?;
    crate::write_atomic(&folder.join("draft.toml"), text.as_bytes()).map_err(|error| error.to_string())?;
    // The id isn't part of a workflow's TOML (it is its folder's name).
    let saved_as = folder.join("saved_as");
    if draft.id.is_empty() {
        let _ = std::fs::remove_file(&saved_as);
        Ok(())
    } else {
        crate::write_atomic(&saved_as, draft.id.as_bytes()).map_err(|error| error.to_string())
    }
}

/// Your message, written down before the worker is asked. `files` are already saved in
/// [`files_dir`]; a message may be only files.
pub fn say(company: &Path, fox: &str, text: &str, files: &[PathBuf]) -> Result<Turn, String> {
    let text = text.trim();
    if text.is_empty() && files.is_empty() {
        return Err("Write something to send.".into());
    }
    if text.len() > MAX_MESSAGE {
        return Err(format!("Keep a message under {} KB.", MAX_MESSAGE / 1000));
    }
    let turn = Turn { ts: crate::time::now(), by: GOD.into(), text: text.to_string(), files: files.to_vec(), ..Turn::default() };
    append(company, fox, &turn)?;
    Ok(turn)
}

/// A message by `by` (a bot's id, or GOD) kept as it was said elsewhere: a bot's mail you
/// answered from Needs you, so your DM with it holds both sides.
pub fn record(company: &Path, fox: &str, by: &str, text: &str) -> Result<Turn, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Nothing to keep.".into());
    }
    let turn = Turn { ts: crate::time::now(), by: by.to_string(), text: text.to_string(), ..Turn::default() };
    append(company, fox, &turn)?;
    Ok(turn)
}

/// Starts over: the conversation and its draft go.
pub fn clear(company: &Path, fox: &str) -> Result<(), String> {
    let folder = dir(company, fox);
    match std::fs::remove_dir_all(&folder) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", folder.display())),
    }
}

/// What the worker is asked after each of your messages: the conversation, the draft as it
/// stands, and the JSON to reply with.
pub fn prompt(offer: &Offer, name: &str, turns: &[Turn], draft: Option<&Workflow>) -> String {
    let workers = offer
        .workers
        .iter()
        .map(|(id, name, role)| if role.is_empty() { format!("{id} ({name})") } else { format!("{id} ({name}, {role})") })
        .collect::<Vec<_>>()
        .join(", ");
    let list = |items: &[String]| if items.is_empty() { "(none)".to_string() } else { items.join(", ") };
    let skip = turns.len().saturating_sub(PROMPT_TURNS);
    let mut talk: Vec<String> = Vec::new();
    // Older messages, in one line: what the user said, shortened.
    if skip > 0 {
        let said: Vec<String> = turns[..skip].iter().filter(|turn| turn.yours()).map(|turn| turn.text.trim().replace('\n', " ")).collect();
        let said: String = said.join(" / ").chars().take(300).collect();
        talk.push(format!("(Earlier, {skip} messages; the user said: {said})"));
    }
    talk.extend(turns.iter().skip(skip).map(|turn| format!("{}: {}", if turn.yours() { "User" } else { name }, said(turn))));
    let current = match draft {
        Some(draft) => format!("The draft so far (TOML):\n<draft>\n{}</draft>\n\n", toml::to_string(draft).unwrap_or_default()),
        None => "There is no draft yet.\n\n".to_string(),
    };
    format!(
        "You are {name}, helping the user set up a workflow (a routine run by AI bots, step by step) for the company {company}. \
         You talk with the user and keep a draft of the workflow up to date as they answer.\n\n\
         The conversation:\n<conversation>\n{talk}\n</conversation>\n\n{current}\
         Reply with one JSON object and nothing else, with these keys:\n\
         - \"reply\": what you say back, one to three short sentences\n\
         - \"questions\": up to {max} short answers the user can tap to reply (to your clarifying question), or []\n\
         - \"draft\": the whole draft as it now stands, or null while you don't know enough. When given, it has the keys \
           \"name\", \"when\" ({{\"kind\": \"weekly\", \"day\": one of {days}, \"time\": \"HH:MM\"}}, {{\"kind\": \"daily\", \"time\": \"HH:MM\"}}, \
           {{\"kind\": \"monthly\", \"day\": 1 to 31, \"time\": \"HH:MM\"}} or {{\"kind\": \"manual\"}}), \"budget_per_run\" (whole dollars), \"steps\" (a list of {{\"title\", \"rule\", \"who\"}} where \"who\" is \
           {{\"kind\": \"worker\", \"id\": a worker id}}, {{\"kind\": \"by_where\", \"options\": [two or more worker ids], \"rule\": how the step before picks}} \
           or {{\"kind\": \"you\"}}), \"project\" (one of {projects}, or \"\") and \"channel\" (one of {channels}, or \"\")\n\n\
         Ask about what you can't guess (which project, how often, who approves); don't ask about what the user already said.\n\
         Workers (id, then name and role): {workers}\n",
        company = offer.company,
        talk = talk.join("\n"),
        max = MAX_QUESTIONS,
        days = DAYS.join(", "),
        projects = list(&offer.projects),
        channels = list(&offer.channels),
        workers = if workers.is_empty() { "(none)".to_string() } else { workers },
    )
}

/// The worker's reply, read: what it says, its quick replies, and the draft if it gave one. A
/// draft that doesn't hold up leaves the one before, and says why in `draft_error`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub text: String,
    pub questions: Vec<String>,
    pub draft: Option<Workflow>,
    pub draft_error: Option<String>,
}

#[derive(Deserialize)]
struct RawReply {
    #[serde(default)]
    reply: String,
    #[serde(default)]
    questions: Vec<serde_json::Value>,
    #[serde(default)]
    draft: Option<serde_json::Value>,
}

/// Reads a reply: the first JSON object in it. Anything else is an error (the reason, for
/// "Reed couldn't answer that: …"), and nothing is written.
pub fn parse_reply(reply: &str, offer: &Offer) -> Result<Reply, String> {
    if reply.trim().is_empty() {
        return Err("the reply was empty".into());
    }
    let raw = reply
        .find('{')
        .zip(reply.rfind('}'))
        .filter(|(start, end)| end > start)
        .and_then(|(start, end)| serde_json::from_str::<RawReply>(&reply[start..=end]).ok())
        .ok_or("the reply wasn't the JSON asked for")?;
    let questions = raw
        .questions
        .iter()
        .filter_map(|value| value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(|text| text.chars().take(80).collect()))
        .take(MAX_QUESTIONS)
        .collect();
    let (draft, draft_error) = match raw.draft.filter(|value| !value.is_null()) {
        None => (None, None),
        Some(value) => match workflow::parse_draft(&value.to_string(), offer) {
            Ok(draft) => (Some(draft), None),
            Err(why) => (None, Some(why)),
        },
    };
    let text = raw.reply.trim().chars().take(MAX_MESSAGE).collect::<String>();
    if text.is_empty() && draft.is_none() {
        return Err("the reply said nothing".into());
    }
    Ok(Reply { text, questions, draft, draft_error })
}

/// The steps of `after` that differ from `before` (new, or a changed title, rule or who): the
/// ones the panel marks "just changed".
pub fn changed_steps(before: Option<&Workflow>, after: &Workflow) -> Vec<usize> {
    after
        .steps
        .iter()
        .enumerate()
        .filter(|(ix, step)| before.and_then(|before| before.steps.get(*ix)) != Some(*step))
        .map(|(ix, _)| ix)
        .collect()
}

/// Whether `after`'s budget per run differs from `before`'s (a first draft's counts as new): the
/// panel marks its Budget row "changed".
pub fn budget_changed(before: Option<&Workflow>, after: &Workflow) -> bool {
    before.map(|before| before.budget_per_run) != Some(after.budget_per_run)
}

/// A change you make to the draft's steps by hand, beside the conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum StepEdit {
    /// A new title for step `n` (from 0).
    Rename(usize, String),
    /// Who does step `n`.
    Assign(usize, workflow::Who),
    Remove(usize),
    /// A new last step, done by you until someone else is picked.
    Add(String),
}

/// Applies `edit` to your draft with `fox` and saves it; the lead reads the draft as it stands
/// on your next message. A title can't be empty.
pub fn edit_step(company: &Path, fox: &str, edit: StepEdit) -> Result<Workflow, String> {
    let mut draft = draft(company, fox).ok_or_else(|| "There is no draft to change.".to_string())?;
    let title = |text: &str| {
        let text = text.trim();
        if text.is_empty() { Err("A step needs a title.".to_string()) } else { Ok(text.chars().take(120).collect::<String>()) }
    };
    let missing = || "That step is gone.".to_string();
    match edit {
        StepEdit::Rename(n, text) => draft.steps.get_mut(n).ok_or_else(missing)?.title = title(&text)?,
        StepEdit::Assign(n, who) => draft.steps.get_mut(n).ok_or_else(missing)?.who = who,
        StepEdit::Remove(n) => {
            if n >= draft.steps.len() {
                return Err(missing());
            }
            draft.steps.remove(n);
        },
        StepEdit::Add(text) => draft.steps.push(workflow::Step { title: title(&text)?, rule: String::new(), who: workflow::Who::You }),
    }
    save_draft(company, fox, &draft)?;
    Ok(draft)
}

/// Whether a channel post reads like asking for a workflow: generous, a word or two is enough.
pub fn reads_like_a_workflow(text: &str) -> bool {
    const WORDS: [&str; 22] = [
        "workflow", "routine", "every", "each", "daily", "weekly", "monthly", "schedule", "recurring", "automate", "monday", "tuesday",
        "wednesday", "thursday", "friday", "saturday", "sunday", "morning", "nightly", "whenever", "set up", "each week",
    ];
    let lower = text.to_lowercase();
    WORDS.iter().any(|word| {
        lower.match_indices(word).any(|(at, _)| {
            let before = lower[..at].chars().next_back().is_none_or(|ch| !ch.is_alphanumeric());
            let after = lower[at + word.len()..].chars().next().is_none_or(|ch| !ch.is_alphanumeric());
            before && after
        })
    })
}

/// What a worker (not the lead drafting a workflow) is asked after each of your messages: the
/// conversation, and to answer the last one in plain text. Who it is comes in the system prompt.
pub fn chat_prompt(company: &str, name: &str, turns: &[Turn]) -> String {
    let skip = turns.len().saturating_sub(PROMPT_TURNS);
    let mut talk: Vec<String> = Vec::new();
    if skip > 0 {
        talk.push(format!("(Earlier, {skip} messages left out.)"));
    }
    talk.extend(turns.iter().skip(skip).map(|turn| format!("{}: {}", if turn.yours() { "User" } else { name }, said(turn))));
    format!(
        "You are {name}, a bot in the company {company}, in a direct conversation with the user (who runs the company). \
         You have no tools here: you can't run anything, read files or change anything, so answer from what you know and \
         say plainly when something needs a task instead.\n\n\
         The conversation:\n<conversation>\n{}\n</conversation>\n\n\
         Reply to the user's last message in plain text, as {name}, briefly (a few sentences at most).",
        talk.join("\n"),
    )
}

/// Writes a worker's plain answer down (see [`chat_prompt`]); an empty one is an error.
pub fn answer_text(company: &Path, fox: &str, reply: &str, by: Option<&WrittenBy>) -> Result<Turn, String> {
    let text: String = reply.trim().chars().take(MAX_MESSAGE).collect();
    if text.is_empty() {
        return Err("the reply was empty".into());
    }
    let turn = Turn {
        ts: crate::time::now(),
        by: fox.to_string(),
        text,
        agent: by.map(|by| by.agent.clone()),
        model: by.map(|by| by.model.clone()),
        ..Turn::default()
    };
    append(company, fox, &turn)?;
    Ok(turn)
}

/// Writes the worker's reply down, and its draft (keeping the one before when it gave none).
pub fn answer(company: &Path, fox: &str, reply: &Reply, by: Option<&WrittenBy>) -> Result<Turn, String> {
    if let Some(draft) = &reply.draft {
        // Once Create saved the draft, it carries that workflow's id; a later reply keeps it, so
        // Save updates the same workflow.
        let id = self::draft(company, fox).map(|before| before.id).unwrap_or_default();
        save_draft(company, fox, &Workflow { id, ..draft.clone() })?;
    }
    let mut text = reply.text.clone();
    if let Some(why) = &reply.draft_error {
        text.push_str(&format!("\n\n(I couldn't update the draft: {why}.)"));
    }
    let turn = Turn {
        ts: crate::time::now(),
        by: fox.to_string(),
        text: text.trim().to_string(),
        questions: reply.questions.clone(),
        drafted: reply.draft.is_some(),
        files: Vec::new(),
        agent: by.map(|by| by.agent.clone()),
        model: by.map(|by| by.model.clone()),
    };
    append(company, fox, &turn)?;
    Ok(turn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Offer {
            company: "Kitsune Studio".into(),
            workers: vec![("reed".into(), "Reed".into(), "ceo".into()), ("ren".into(), "Ren".into(), "backend".into())],
            projects: vec!["booking".into()],
            channels: vec!["launch".into()],
        }
    }

    /// A DM turn keeps the files that came with it, and the bot's prompt names their paths.
    #[test]
    fn a_turn_with_files_names_them_in_the_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path();
        let saved = files_dir(company, "mira").join("ci-log.txt");
        let turn = say(company, "mira", "Does this change the list?", std::slice::from_ref(&saved)).unwrap();
        assert_eq!(turn.files, std::slice::from_ref(&saved));
        assert_eq!(turns(company, "mira")[0].files, std::slice::from_ref(&saved));
        let prompt = chat_prompt("Acme", "Mira", &turns(company, "mira"));
        assert!(prompt.contains(&format!("(They attached these files: {})", saved.display())), "{prompt}");
        // Only files is a message too; nothing at all is not.
        assert!(say(company, "mira", " ", std::slice::from_ref(&saved)).is_ok());
        assert!(say(company, "mira", " ", &[]).is_err());
    }

    #[test]
    fn steps_are_edited_by_hand_and_kept() {
        use crate::workflow::{Step, Who};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        assert!(edit_step(company, "reed", StepEdit::Add("Read".into())).is_err(), "no draft yet");
        let step = |title: &str| Step { title: title.into(), rule: String::new(), who: Who::Worker { id: "reed".into() } };
        let first = Workflow { name: "Weekly".into(), steps: vec![step("Read the orders"), step("Write a brief")], ..Default::default() };
        save_draft(company, "reed", &first).unwrap();
        edit_step(company, "reed", StepEdit::Rename(0, "  Read last week's orders ".into())).unwrap();
        edit_step(company, "reed", StepEdit::Assign(1, Who::Worker { id: "ren".into() })).unwrap();
        let added = edit_step(company, "reed", StepEdit::Add("Approve".into())).unwrap();
        assert_eq!(added.steps[2].who, Who::You);
        assert!(edit_step(company, "reed", StepEdit::Rename(1, " ".into())).is_err());
        assert!(edit_step(company, "reed", StepEdit::Remove(9)).is_err());
        edit_step(company, "reed", StepEdit::Remove(1)).unwrap();
        let kept = draft(company, "reed").unwrap();
        let titles: Vec<&str> = kept.steps.iter().map(|step| step.title.as_str()).collect();
        assert_eq!(titles, ["Read last week's orders", "Approve"]);
        // The lead's next prompt carries the edited draft.
        assert!(prompt(&offer(), "Reed", &[], Some(&kept)).contains("Read last week's orders"));
    }

    #[test]
    fn a_workers_direct_conversation_is_plain_text() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        say(company, "ren", "How is the calendar fix going?", &[]).unwrap();
        let prompt = chat_prompt("Kitsune Studio", "Ren", &turns(company, "ren"));
        assert!(prompt.contains("User: How is the calendar fix going?") && prompt.contains("no tools"), "{prompt}");
        assert!(!prompt.contains("JSON"), "no workflow draft: {prompt}");
        assert!(answer_text(company, "ren", "  \n ", None).is_err());
        let turn = answer_text(company, "ren", " Nearly done: the time zones are next. ", None).unwrap();
        assert_eq!(turn.text, "Nearly done: the time zones are next.");
        assert_eq!(turns(company, "ren").len(), 2);
        assert!(draft(company, "ren").is_none());
    }

    /// An answer keeps the agent and model that wrote it, so a switch shows in the history; a
    /// line written before the fields existed still reads, with neither.
    #[test]
    fn an_answer_keeps_who_wrote_it() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let by = WrittenBy { agent: "codex".into(), model: String::new() };
        answer_text(company, "ren", "Done.", Some(&by)).unwrap();
        answer(company, "ren", &parse_reply(r#"{"reply": "Anything else?"}"#, &offer()).unwrap(), Some(&WrittenBy { agent: "claude".into(), model: "haiku".into() })).unwrap();
        let read = turns(company, "ren");
        assert_eq!((read[0].agent.as_deref(), read[0].model.as_deref()), (Some("codex"), Some("")));
        assert_eq!((read[1].agent.as_deref(), read[1].model.as_deref()), (Some("claude"), Some("haiku")));
        let old: Turn = serde_json::from_str(r#"{"ts":"2026-12-01T00:00:00Z","by":"ren","text":"Hi"}"#).unwrap();
        assert_eq!((old.agent, old.model), (None, None));
        let line = serde_json::to_string(&Turn { by: "ren".into(), ..Turn::default() }).unwrap();
        assert!(!line.contains("agent") && !line.contains("model"), "{line}");
    }

    #[test]
    fn a_reply_with_a_question_and_no_draft_yet() {
        let reply = parse_reply(
            r#"Sure. {"reply": "Which project should it work in?", "questions": ["booking", "", "Neither"], "draft": null}"#,
            &offer(),
        )
        .unwrap();
        assert_eq!(reply.text, "Which project should it work in?");
        assert_eq!(reply.questions, vec!["booking", "Neither"]);
        assert_eq!((reply.draft, reply.draft_error), (None, None));
    }

    #[test]
    fn a_reply_with_a_draft_and_one_whose_draft_doesnt_hold_up() {
        let good = r#"{"reply": "Here it is.", "questions": [], "draft": {"name": "Weekly fix", "when": {"kind": "weekly", "day": "monday", "time": "09:00"},
            "budget_per_run": 10, "steps": [{"title": "Fix", "rule": "If small.", "who": {"kind": "worker", "id": "Ren"}}, {"title": "Approve", "rule": "", "who": {"kind": "you"}}],
            "project": "booking", "channel": ""}}"#;
        let reply = parse_reply(good, &offer()).unwrap();
        let draft = reply.draft.unwrap();
        assert_eq!((draft.name.as_str(), draft.steps.len()), ("Weekly fix", 2));
        let bad = r#"{"reply": "Updated.", "draft": {"name": "X", "steps": [{"title": "A", "rule": "", "who": {"kind": "worker", "id": "nobody"}}]}}"#;
        let reply = parse_reply(bad, &offer()).unwrap();
        assert!(reply.draft.is_none());
        assert!(reply.draft_error.unwrap().contains("nobody"));
        // Plain text isn't a reply.
        assert_eq!(parse_reply("Happy to help.", &offer()).unwrap_err(), "the reply wasn't the JSON asked for");
        assert!(parse_reply("  ", &offer()).is_err());
    }

    #[test]
    fn a_long_conversation_keeps_the_last_twenty_and_sums_up_the_rest_in_a_line() {
        let turns: Vec<Turn> = (0..25)
            .map(|n| Turn { by: if n % 2 == 0 { GOD.into() } else { "reed".into() }, text: format!("message {n}"), ..Turn::default() })
            .collect();
        let text = prompt(&offer(), "Reed", &turns, None);
        assert!(text.contains("(Earlier, 5 messages; the user said: message 0 / message 2 / message 4)"), "{text}");
        assert!(!text.contains("User: message 4\n") && text.contains("Reed: message 5") && text.contains("User: message 24"), "{text}");
    }

    #[test]
    fn changed_steps_and_what_reads_like_a_workflow() {
        let step = |title: &str| crate::workflow::Step { title: title.into(), rule: String::new(), who: crate::workflow::Who::You };
        let before = Workflow { steps: vec![step("A"), step("B")], ..Workflow::default() };
        let after = Workflow { steps: vec![step("A"), step("B2"), step("C")], ..Workflow::default() };
        assert_eq!(changed_steps(Some(&before), &after), vec![1, 2]);
        assert_eq!(changed_steps(None, &after), vec![0, 1, 2]);
        assert!(!budget_changed(Some(&before), &after));
        assert!(budget_changed(Some(&before), &Workflow { budget_per_run: 10.0, ..after.clone() }));
        assert!(budget_changed(None, &after));
        assert!(reads_like_a_workflow("@Reed every Monday send me the numbers"));
        assert!(reads_like_a_workflow("@Reed can you set up a workflow for refunds?"));
        assert!(!reads_like_a_workflow("@Reed what's the status of the checkout fix?"));
        assert!(!reads_like_a_workflow("@Reed everyone liked it"), "whole words");
    }

    #[test]
    fn the_conversation_and_its_draft_are_kept_beside_notes_and_go_on_start_over() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        assert!(say(company, "reed", "  ", &[]).is_err());
        say(company, "reed", "Every Monday, fix the top complaint.", &[]).unwrap();
        let reply = parse_reply(
            r#"{"reply": "Drafted.", "questions": ["Ask me first"], "draft": {"name": "Top complaint", "budget_per_run": 5, "steps": [{"title": "Fix", "rule": "", "who": {"kind": "worker", "id": "ren"}}]}}"#,
            &offer(),
        )
        .unwrap();
        assert_eq!(reply.draft_error, None);
        let turn = answer(company, "reed", &reply, None).unwrap();
        assert!(turn.drafted && !turn.yours());
        let all = turns(company, "reed");
        assert_eq!(all.len(), 2);
        assert!(all[0].yours() && all[1].questions == vec!["Ask me first"]);
        assert_eq!(draft(company, "reed").unwrap().name, "Top complaint");
        // The prompt carries the conversation and the draft.
        let text = prompt(&offer(), "Reed", &all, draft(company, "reed").as_ref());
        assert!(text.contains("User: Every Monday, fix the top complaint.") && text.contains("Reed: Drafted.") && text.contains("Top complaint"), "{text}");
        assert!(text.contains("ren (Ren, backend)") && text.contains("one of booking"), "{text}");
        // A reply with no draft keeps the one before.
        answer(company, "reed", &parse_reply(r#"{"reply": "Anything else?"}"#, &offer()).unwrap(), None).unwrap();
        assert_eq!(draft(company, "reed").unwrap().name, "Top complaint");
        // Once saved as a workflow, the draft keeps its id through later replies.
        let saved = Workflow { id: "top-complaint".into(), ..draft(company, "reed").unwrap() };
        save_draft(company, "reed", &saved).unwrap();
        answer(company, "reed", &reply, None).unwrap();
        assert_eq!(draft(company, "reed").unwrap().id, "top-complaint");
        clear(company, "reed").unwrap();
        assert!(turns(company, "reed").is_empty() && draft(company, "reed").is_none());
    }
}
