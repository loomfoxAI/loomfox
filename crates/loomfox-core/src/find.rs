//! Search inside a company (⌘K in Companies mode): its tasks, bots, messages (channel posts and
//! task chats) and task reports. Only this company's folder is read; nothing is indexed or kept.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::channel;
use crate::fox::GOD;
use crate::task::{self, TaskStatus};
use crate::Company;

/// What a hit is, in the order groups are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Task,
    Bot,
    Message,
    File,
}

/// The most hits of one kind a search returns.
pub const LIMIT: usize = 30;

/// Where a hit leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A task, by project id and task key.
    Task { project: String, key: String },
    /// A bot, by id.
    Bot(String),
    /// A channel post, by channel name and post id.
    Post { channel: String, post: String },
    /// A file, with the task it belongs to.
    File { path: PathBuf, project: String, key: String },
}

/// One thing that matches.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub kind: Kind,
    /// The first line.
    pub title: String,
    /// The second line's parts (an id, who, where).
    pub meta: Vec<String>,
    /// A few words around the match, when it is outside the title.
    pub snippet: Option<String>,
    /// More text for a preview: a task's description, a whole message, a report's start.
    pub body: String,
    /// When it last changed (RFC 3339), if known.
    pub at: String,
    /// A task's status, for a task (and its report or chat).
    pub status: Option<TaskStatus>,
    /// The bot it is about or from, by id.
    pub fox: Option<String>,
    /// A task's branch.
    pub branch: Option<String>,
    pub target: Target,
    /// Lower is better: 0 the title starts with the query, 1 a word in the title does, 2 the
    /// title contains it, 3 only the rest does.
    pub rank: u8,
}

/// How well `query` (already lowercased and trimmed) matches a title and the other text.
fn rank(query: &str, title: &str, rest: &[&str]) -> Option<u8> {
    let title = title.to_lowercase();
    if title.starts_with(query) {
        return Some(0);
    }
    if let Some(at) = title.find(query) {
        let word = title[..at].ends_with(|ch: char| !ch.is_alphanumeric());
        return Some(if word { 1 } else { 2 });
    }
    rest.iter().any(|text| text.to_lowercase().contains(query)).then_some(3)
}

/// Up to `width` characters of `text` on one line around the first match of `query`, with `…`
/// where it was cut. None when `text` doesn't contain it.
pub fn snippet(text: &str, query: &str, width: usize) -> Option<String> {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = flat.chars().collect();
    let lower: Vec<char> = flat.to_lowercase().chars().collect();
    let wanted: Vec<char> = query.trim().to_lowercase().chars().collect();
    // Lowercasing can change the length of a few characters; then fall back to the start.
    let at = if lower.len() == chars.len() && !wanted.is_empty() {
        lower.windows(wanted.len()).position(|window| window == wanted.as_slice())?
    } else {
        flat.to_lowercase().contains(&query.trim().to_lowercase()).then_some(0)?
    };
    let start = at.saturating_sub(width / 3);
    let end = (start + width).min(chars.len());
    let start = end.saturating_sub(width).min(start);
    let mut out: String = chars[start..end].iter().collect();
    if start > 0 {
        out.insert(0, '…');
    }
    if end < chars.len() {
        out.push('…');
    }
    Some(out)
}

/// The places of `query` in `text`, ignoring case, as byte ranges of `text`: for highlighting.
pub fn ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let lower = text.to_lowercase();
    // Lowercasing changed byte offsets: no highlight rather than a wrong one.
    if lower.len() != text.len() {
        return Vec::new();
    }
    let query = query.to_lowercase();
    lower.match_indices(&query).map(|(at, found)| at..at + found.len()).filter(|range| text.is_char_boundary(range.end)).collect()
}

const SNIPPET: usize = 90;
const BODY: usize = 600;

fn excerpt(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(BODY) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

/// Every bot of `company`, in its order: what the Bots filter lists before anything is typed
/// (Message a bot… opens it so).
pub fn bots(company: &Company) -> Vec<Hit> {
    company
        .foxes()
        .into_iter()
        .map(|fox| {
            let role = fox.role.clone().unwrap_or_default();
            Hit {
                kind: Kind::Bot,
                title: fox.name.clone(),
                meta: [role].into_iter().filter(|role| !role.is_empty()).collect(),
                snippet: None,
                body: String::new(),
                at: String::new(),
                status: None,
                fox: Some(fox.id.clone()),
                branch: None,
                target: Target::Bot(fox.id.clone()),
                rank: 0,
            }
        })
        .collect()
}

/// Everything in `company` that matches `query`, ignoring case: tasks, then bots, messages and
/// files; best first in each kind, then newest, at most [`LIMIT`] of each. An empty query finds
/// nothing.
pub fn find(company: &Company, query: &str) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let foxes = company.foxes();
    let names: HashMap<String, String> = foxes.iter().map(|fox| (fox.id.clone(), fox.name.clone())).collect();
    let fox_ids: Vec<String> = foxes.iter().map(|fox| fox.id.clone()).collect();
    let who = |id: &str| -> String {
        if id == GOD {
            "you".into()
        } else {
            // Never the id itself: a line Loomfox kept no record of, or an id no bot has, says so.
            crate::approval::requester_words(id).or_else(|| names.get(id).cloned()).unwrap_or_else(|| crate::fox::UNKNOWN_NAME.to_string())
        }
    };
    let mut hits = Vec::new();
    for fox in &foxes {
        let role = fox.role.clone().unwrap_or_default();
        if let Some(rank) = rank(&query, &fox.name, &[&fox.id, &role]) {
            hits.push(Hit {
                kind: Kind::Bot,
                title: fox.name.clone(),
                meta: [role.clone()].into_iter().filter(|role| !role.is_empty()).collect(),
                snippet: None,
                body: String::new(),
                at: String::new(),
                status: None,
                fox: Some(fox.id.clone()),
                branch: None,
                target: Target::Bot(fox.id.clone()),
                rank,
            });
        }
    }
    for project in company.projects() {
        for task in task::list(&project, &fox_ids, &|id| who(id)) {
            let id = task.id.clone().unwrap_or_else(|| task.key.clone());
            let mut meta = vec![id.clone()];
            meta.extend(task.fox.as_deref().map(&who));
            meta.push(project.name.clone());
            if task.archived {
                meta.push("archived".into());
            }
            let labels = task.labels.join(" ");
            if let Some(rank) = rank(&query, &task.title, &[&id, &task.body, &labels]) {
                hits.push(Hit {
                    kind: Kind::Task,
                    title: task.title.clone(),
                    meta: meta.clone(),
                    snippet: (rank == 3).then(|| snippet(&task.body, &query, SNIPPET)).flatten(),
                    body: excerpt(&task.body),
                    at: task.updated.clone(),
                    status: Some(task.status),
                    fox: task.fox.clone(),
                    branch: task.branch.clone(),
                    target: Target::Task { project: project.id.clone(), key: task.key.clone() },
                    rank,
                });
            }
            for message in task::chat(&project, &task) {
                if !message.text.to_lowercase().contains(&query) {
                    continue;
                }
                hits.push(Hit {
                    kind: Kind::Message,
                    title: format!("{id} · {}", who(&message.by)),
                    meta: vec![task.title.clone()],
                    snippet: snippet(&message.text, &query, SNIPPET),
                    body: excerpt(&message.text),
                    at: message.ts.clone(),
                    status: Some(task.status),
                    fox: (message.by != GOD && message.by != crate::channel::UNVERIFIED).then(|| message.by.clone()),
                    branch: None,
                    target: Target::Task { project: project.id.clone(), key: task.key.clone() },
                    rank: 3,
                });
            }
            if task.file.is_none() {
                continue;
            }
            let report = crate::orchestrate::report_file(&project, &task);
            let Some(text) = crate::read_regular(&report) else { continue };
            let name = format!("tasks/{}", report.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default());
            if let Some(rank) = rank(&query, &name, &[&text]) {
                hits.push(Hit {
                    kind: Kind::File,
                    title: name,
                    meta: vec![project.name.clone(), format!("{id}'s report")],
                    snippet: (rank == 3).then(|| snippet(&text, &query, SNIPPET)).flatten(),
                    body: excerpt(&text),
                    at: task.updated.clone(),
                    status: Some(task.status),
                    fox: task.fox.clone(),
                    branch: None,
                    target: Target::File { path: report, project: project.id.clone(), key: task.key.clone() },
                    rank,
                });
            }
        }
    }
    for channel in channel::list(&company.path) {
        for post in channel::posts(&channel) {
            if !post.text.to_lowercase().contains(&query) {
                continue;
            }
            let by = if post.by_name.is_empty() { who(&post.by) } else { post.by_name.clone() };
            hits.push(Hit {
                kind: Kind::Message,
                title: format!("#{} · {by}", channel.name),
                meta: Vec::new(),
                snippet: snippet(&post.text, &query, SNIPPET),
                body: excerpt(&post.text),
                at: post.ts.clone(),
                status: None,
                fox: names.contains_key(&post.by).then(|| post.by.clone()),
                branch: None,
                target: Target::Post { channel: channel.name.clone(), post: post.id.clone() },
                rank: 3,
            });
        }
    }
    hits.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.rank.cmp(&b.rank)).then(b.at.cmp(&a.at)));
    let mut counts: HashMap<Kind, usize> = HashMap::new();
    hits.retain(|hit| {
        let count = counts.entry(hit.kind).or_default();
        *count += 1;
        *count <= LIMIT
    });
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{self, KS};

    fn company() -> (tempfile::TempDir, Company) {
        let dir = fixture::loomfox();
        let root = dir.path();
        let tasks = format!("{KS}/projects/booking/tasks");
        fixture::write(
            root,
            &format!("{tasks}/1-fix-time-zones.md"),
            "+++\nid = \"KTS-1\"\ntitle = \"Fix the signup form's time zones\"\nstatus = \"doing\"\nfox = \"ren\"\nbranch = \"ren/kts-1\"\nupdated = \"2026-12-04T09:00:00Z\"\n+++\n\nStore times as UTC.\n",
        );
        fixture::write(
            root,
            &format!("{tasks}/2-stripe.md"),
            "+++\nid = \"KTS-2\"\ntitle = \"Add Stripe checkout\"\nstatus = \"review\"\nupdated = \"2026-12-05T09:00:00Z\"\n+++\n\nWatch for a TIMEOUT from the API.\n",
        );
        fixture::write(root, &format!("{tasks}/2-stripe.report.md"), "Done. The webhook times out after 10s.\n");
        fixture::write(
            root,
            &format!("{tasks}/2-stripe.chat.jsonl"),
            "{\"ts\":\"2026-12-05T10:00:00Z\",\"by\":\"GOD\",\"text\":\"What time does it ship?\"}\n{\"ts\":\"2026-12-05T10:01:00Z\",\"by\":\"ren\",\"text\":\"Tomorrow.\"}\n",
        );
        fixture::write(root, &format!("{KS}/channels/launch/channel.toml"), "name = \"launch\"\n");
        fixture::write(
            root,
            &format!("{KS}/channels/launch/messages.jsonl"),
            "{\"id\":\"p1\",\"ts\":\"2026-12-06T08:00:00Z\",\"by\":\"ren\",\"by_name\":\"ren\",\"text\":\"Can we ship before the time change?\"}\n{\"id\":\"p2\",\"ts\":\"2026-12-06T08:05:00Z\",\"by\":\"GOD\",\"text\":\"Yes.\"}\n",
        );
        fixture::write(root, &format!("{KS}/foxes/tim/fox.toml"), "name = \"Timo\"\nrole = \"time keeper\"\n");
        let company = Company::open(&root.join(KS)).unwrap();
        (dir, company)
    }

    #[test]
    fn bots_lists_every_bot_with_its_role_for_message_a_bot() {
        let (_dir, company) = company();
        let hits = bots(&company);
        assert!(!hits.is_empty() && hits.iter().all(|hit| hit.kind == Kind::Bot));
        let timo = hits.iter().find(|hit| hit.title == "Timo").expect("Timo is listed");
        assert_eq!(timo.meta, ["time keeper"]);
        assert_eq!(timo.target, Target::Bot("tim".into()));
        assert!(find(&company, "").is_empty(), "find itself still waits for a query");
    }

    #[test]
    fn a_query_finds_tasks_bots_messages_and_reports_of_the_company() {
        let (_dir, company) = company();
        let hits = find(&company, "  TIME ");
        let titles: Vec<(Kind, &str)> = hits.iter().map(|hit| (hit.kind, hit.title.as_str())).collect();
        assert_eq!(
            titles,
            [
                (Kind::Task, "Fix the signup form's time zones"),
                (Kind::Task, "Add Stripe checkout"),
                (Kind::Bot, "Timo"),
                // Written straight into the file, never kept by a session host: unverified.
                (Kind::Message, "#launch · ren (unverified)"),
                // Your line written straight into the chat file, never kept: unverified.
                (Kind::Message, "KTS-2 · Unverified note"),
                (Kind::File, "tasks/2-stripe.report.md"),
            ]
        );
        let first = &hits[0];
        assert_eq!(first.meta, ["KTS-1", "ren", "booking"]);
        assert_eq!(first.status, Some(TaskStatus::Doing));
        assert_eq!(first.branch.as_deref(), Some("ren/kts-1"));
        assert_eq!(first.target, Target::Task { project: "booking".into(), key: "1".into() });
        assert_eq!(first.snippet, None, "the title matched");
        assert_eq!(hits[1].snippet.as_deref(), Some("Watch for a TIMEOUT from the API."));
        assert_eq!(hits[3].target, Target::Post { channel: "launch".into(), post: "p1".into() });
        assert_eq!(hits[4].target, Target::Task { project: "booking".into(), key: "2".into() });
    }

    #[test]
    fn an_empty_or_unmatched_query_finds_nothing() {
        let (_dir, company) = company();
        assert!(find(&company, "   ").is_empty());
        assert!(find(&company, "zebra").is_empty());
    }

    #[test]
    fn a_task_is_found_by_its_short_id() {
        let (_dir, company) = company();
        let hits = find(&company, "kts-2");
        assert_eq!(hits.first().map(|hit| hit.title.as_str()), Some("Add Stripe checkout"));
    }

    #[test]
    fn titles_starting_with_the_query_come_first() {
        assert_eq!(rank("fix", "Fix login", &[]), Some(0));
        assert_eq!(rank("login", "Fix login", &[]), Some(1));
        assert_eq!(rank("ogin", "Fix login", &[]), Some(2));
        assert_eq!(rank("auth", "Fix login", &["the auth flow"]), Some(3));
        assert_eq!(rank("auth", "Fix login", &[]), None);
    }

    #[test]
    fn a_snippet_is_one_line_around_the_match() {
        let text = format!("{}\nthe time is now\n{}", "a".repeat(100), "b".repeat(100));
        let got = snippet(&text, "TIME", 30).unwrap();
        assert!(got.starts_with('…') && got.ends_with('…'), "{got}");
        assert!(got.contains("the time is now"), "{got}");
        assert!(!got.contains('\n'));
        assert_eq!(snippet("short text", "text", 30).as_deref(), Some("short text"));
        assert_eq!(snippet("short text", "zzz", 30), None);
    }

    #[test]
    fn ranges_mark_every_match_ignoring_case() {
        assert_eq!(ranges("Time to time", "TIME"), [0..4, 8..12]);
        assert!(ranges("Time", " ").is_empty());
    }
}
