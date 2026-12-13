//! What arrived for you, for the sidebar's unread counts: others' posts in each channel, skill
//! answers in your notes, and from each worker its Direct replies and its mail to you (asks,
//! done reports). Posts and replies are a key and the times (Unix seconds) they arrived; the
//! app keeps when you last opened each key and counts what came after. Mail counts while it
//! waits in your box ([`waiting_mail`]), whenever it came.
//!
//! Keys: `channel:{name}`, `notes`, `direct:{worker id}`.

use std::collections::BTreeMap;

use crate::Company;
use crate::channel::{self, LOOMFOX};
use crate::fox::GOD;
use crate::mail::{self, Mailbox};

/// The key of channel `name`.
pub fn channel_key(name: &str) -> String {
    format!("channel:{name}")
}

/// The key of your notes.
pub const NOTES: &str = "notes";

/// The key of your Direct conversation with worker `id`.
pub fn direct_key(id: &str) -> String {
    format!("direct:{id}")
}

/// Everything that arrived for you, by key, oldest first.
pub fn arrivals(company: &Company) -> BTreeMap<String, Vec<u64>> {
    let mut out: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut add = |key: String, ts: &str| {
        if let Some(at) = crate::time::parse_rfc3339(ts) {
            out.entry(key).or_default().push(at);
        }
    };
    for item in channel::list(&company.path) {
        for post in channel::posts(&item) {
            if post.by != GOD && post.by != LOOMFOX {
                add(channel_key(&item.name), &post.ts);
            }
        }
    }
    for post in channel::posts(&channel::notes(&company.path)) {
        if post.by != GOD && post.by != LOOMFOX {
            add(NOTES.to_string(), &post.ts);
        }
    }
    let workers: Vec<String> = company.foxes().into_iter().filter(|fox| !fox.pending).map(|fox| fox.id).collect();
    for id in &workers {
        for turn in crate::workflow_chat::turns(&company.path, id) {
            if turn.by == *id {
                add(direct_key(id), &turn.ts);
            }
        }
    }
    for times in out.values_mut() {
        times.sort_unstable();
    }
    out
}

/// Each bot's mail to you still waiting to be read, by its Direct key: the ids. It counts on the
/// bot's Direct row however long ago it came, until it is read anywhere (its DM shows it, or
/// Needs you): that moves it to `cur/`, so the row, Needs you and the bell agree.
pub fn waiting_mail(company: &Company) -> BTreeMap<String, Vec<String>> {
    let workers: Vec<String> = company.foxes().into_iter().filter(|fox| !fox.pending).map(|fox| fox.id).collect();
    let runs = crate::dispatch::list(company);
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for item in mail::waiting(&company.path, &Mailbox::God) {
        if let Some(id) = sender(&runs, &item.from).filter(|id| workers.contains(id)) {
            out.entry(direct_key(&id)).or_default().push(item.id);
        }
    }
    out
}

/// The bot a message to you is from: its `worker:` box, or the run that wrote it.
fn sender(runs: &[crate::dispatch::Run], from: &str) -> Option<String> {
    if let Some(id) = from.strip_prefix("worker:") {
        return Some(id.to_string());
    }
    let n: u32 = from.strip_prefix("dispatch:")?.parse().ok()?;
    runs.iter().find(|run| run.n == n)?.worker.clone()
}

/// Everything bot `id` sent you, read or not, oldest first: what its DM shows beside the
/// conversation. Waiting mail is what its Direct row counts.
pub fn mail_from(company: &Company, id: &str) -> Vec<mail::Mail> {
    let mut all = mail::delivered(&company.path, &Mailbox::God);
    all.extend(mail::waiting(&company.path, &Mailbox::God));
    let runs = crate::dispatch::list(company);
    all.retain(|item| sender(&runs, &item.from).as_deref() == Some(id));
    all.sort_by(|a, b| a.at.cmp(&b.at).then(a.id.cmp(&b.id)));
    all
}

/// How many of `times` came after `read` (when it was last opened).
pub fn count(times: &[u64], read: u64) -> usize {
    times.iter().filter(|at| **at > read).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestrate::{Message, Sender};

    #[test]
    fn others_posts_skill_answers_replies_and_mail_count_under_their_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("companies/co");
        for id in ["fern", "wren"] {
            let fox = path.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n")).unwrap();
        }
        std::fs::create_dir_all(path.join("projects/shop/sessions/runs")).unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        let company = Company::open(&path).unwrap();
        let launch = channel::create(&path, &channel::NewChannel { name: "launch".into(), ..Default::default() }).unwrap();
        // Yours never count; a worker's post does.
        channel::post(&company, &launch, &Sender::You, "hello", None, &[]).unwrap();
        let post = channel::Post { id: "p1".into(), ts: crate::time::now(), by: "fern".into(), text: "hi".into(), ..Default::default() };
        channel::append_to(&launch, &post).unwrap();
        // Fern's Direct reply, and her mail to you.
        crate::workflow_chat::say(&path, "fern", "how's it going?", &[]).unwrap();
        crate::workflow_chat::answer_text(&path, "fern", "fine").unwrap();
        let message = Message {
            to: GOD,
            kind: crate::mail::Kind::Message,
            subject: "done".into(),
            body: "report".into(),
            reply_to: None,
            task: None,
            interrupt: false,
        };
        let sessions = path.join("projects/shop/sessions");
        let run = crate::dispatch::Run {
            n: 1,
            project: "shop".into(),
            task: None,
            worker: Some("fern".into()),
            by: None,
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: "s1".into(),
            session_file: sessions.join("s1.jsonl"),
            started: String::new(),
            ended: None,
            ended_how: None,
            owner: None,
            memory_base: None,
            memory: None,
            memory_conflict: None,
            file: sessions.join("runs/1.toml"),
        };
        crate::dispatch::save(&run).unwrap();
        crate::orchestrate::send(&company, &Sender::Run(Box::new(run)), message, &[]).unwrap();
        let all = arrivals(&company);
        assert_eq!(all.get("channel:launch").map(Vec::len), Some(1));
        assert_eq!(all.get("direct:fern").map(Vec::len), Some(1), "her reply: {all:?}");
        assert!(!all.contains_key("direct:wren") && !all.contains_key(NOTES));
        // Opened after they came: nothing unread.
        let now = crate::time::now_secs();
        assert_eq!(count(&all["direct:fern"], now), 0);
        assert_eq!(count(&all["direct:fern"], now - 60), 1);
        // Her mail counts while it waits, however long ago it came.
        let waiting = waiting_mail(&company);
        assert_eq!(waiting.get("direct:fern").map(Vec::len), Some(1), "{waiting:?}");
        assert!(!waiting.contains_key("direct:wren"));
    }

    /// A company with bots Mira and Reed, and dispatch run 14 of Mira's on task OPN-4.
    fn mira_company() -> (tempfile::TempDir, Company) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("companies/co");
        for id in ["mira", "reed"] {
            let fox = path.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n")).unwrap();
        }
        let sessions = path.join("projects/opn/sessions");
        std::fs::create_dir_all(sessions.join("runs")).unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        let run = crate::dispatch::Run {
            n: 14,
            project: "opn".into(),
            task: Some("OPN-4".into()),
            worker: Some("mira".into()),
            by: None,
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: "s14".into(),
            session_file: sessions.join("s14.jsonl"),
            started: String::new(),
            ended: None,
            ended_how: None,
            owner: None,
            memory_base: None,
            memory: None,
            memory_conflict: None,
            file: sessions.join("runs/14.toml"),
        };
        crate::dispatch::save(&run).unwrap();
        let company = Company::open(&path).unwrap();
        (dir, company)
    }

    fn task_mail(company: &Company, from: &str, task: Option<&str>, subject: &str) -> mail::Mail {
        mail::post(&company.path, &Mailbox::God, mail::NewMail {
            from: from.into(),
            from_name: "Mira".into(),
            to: GOD.into(),
            kind: mail::Kind::Message,
            subject: subject.into(),
            body: format!("**{subject}**\n\n- the ranking is in the task"),
            reply_to: None,
            task: task.map(str::to_string),
            interrupt: false,
        })
        .unwrap()
    }

    #[test]
    fn a_bots_task_mail_counts_on_its_direct_row_until_read_anywhere() {
        let (_dir, company) = mira_company();
        // Mira's run on OPN-4 writes to you: task-scoped mail, not a DM turn.
        let ready = task_mail(&company, "dispatch:14", Some("OPN-4"), "OPN-4 is ready for review");
        assert!(crate::workflow_chat::turns(&company.path, "mira").is_empty());
        // It counts on Mira's row even when her DM was opened after it came (the old count
        // went by when you opened the DM, so a stale open hid it while Needs you still had it).
        assert_eq!(waiting_mail(&company).get("direct:mira"), Some(&vec![ready.id.clone()]));
        assert!(!arrivals(&company).contains_key("direct:mira"), "mail isn't counted by time");
        // Her DM has it, with its task: what is counted is what the DM shows.
        let shown = mail_from(&company, "mira");
        assert_eq!(shown.iter().map(|item| (item.id.as_str(), item.task.as_deref())).collect::<Vec<_>>(), [(ready.id.as_str(), Some("OPN-4"))]);
        assert!(mail_from(&company, "reed").is_empty());
        // Read (in her DM, or Needs you's Got it): off the row, still in her DM.
        mail::mark_read(&shown[0]).unwrap();
        assert!(waiting_mail(&company).is_empty());
        assert_eq!(mail_from(&company, "mira").len(), 1);
        assert!(mail::waiting(&company.path, &Mailbox::God).is_empty(), "Needs you and the bell read the same box");
    }

    #[test]
    fn mail_from_a_bot_by_its_box_or_any_of_its_runs() {
        let (_dir, company) = mira_company();
        let boxed = task_mail(&company, "worker:mira", None, "a note");
        let run = task_mail(&company, "dispatch:14", Some("OPN-4"), "done");
        let _other = task_mail(&company, "worker:reed", None, "Reed's");
        let _gone = task_mail(&company, "dispatch:99", None, "a run that isn't there");
        let ids: Vec<String> = mail_from(&company, "mira").into_iter().map(|item| item.id).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&boxed.id) && ids.contains(&run.id));
        assert_eq!(waiting_mail(&company).get("direct:mira").map(Vec::len), Some(2));
        assert_eq!(waiting_mail(&company).get("direct:reed").map(Vec::len), Some(1));
    }
}
