//! What arrived for you, for the sidebar's unread counts: others' posts in each channel, skill
//! answers in your notes, and each worker's Direct replies. A bot's mail to you is not a DM: a
//! task's message counts on its task and in Needs you, which read it from your box. Each is a key and the times (Unix seconds) things arrived under it; the app
//! keeps when you last opened each key and counts what came after.
//!
//! Keys: `channel:{name}`, `notes`, `direct:{worker id}`.

use std::collections::BTreeMap;

use crate::Company;
use crate::channel::{self, LOOMFOX};
use crate::fox::GOD;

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
    for item in channel::open(&company.path) {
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

/// The task a message to you is about: the one it names, else the one the run that wrote it
/// (`dispatch:<n>`) works on; `run_task` gives a run's. Every message is one task's or none:
/// a task's counts on the task and in Needs you, never on the bot's Direct row or in its DM,
/// so a sender that leaves `task` out still lands on its task.
pub fn task_of(mail: &crate::mail::Mail, run_task: impl Fn(u32) -> Option<String>) -> Option<String> {
    if let Some(task) = mail.task.as_deref().map(str::trim).filter(|task| !task.is_empty()) {
        return Some(task.to_string());
    }
    let n: u32 = mail.from.strip_prefix("dispatch:")?.parse().ok()?;
    run_task(n).filter(|task| !task.trim().is_empty())
}

/// [`task_of`], with the company's runs read from its files.
pub fn task_of_in(company: &Company, mail: &crate::mail::Mail) -> Option<String> {
    let n: Option<u32> = mail.from.strip_prefix("dispatch:").and_then(|n| n.parse().ok());
    task_of(mail, |_| n.and_then(|n| crate::dispatch::get(company, n)).and_then(|run| run.task))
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
    fn others_posts_skill_answers_and_replies_count_under_their_keys_mail_does_not() {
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
        // Fern's Direct reply, and her run's mail to you about its task (OPN-4 is ready for
        // review): the mail is not a DM, so her Direct row counts only the reply.
        crate::workflow_chat::say(&path, "fern", "how's it going?", &[]).unwrap();
        crate::workflow_chat::answer_text(&path, "fern", "fine", None, "").unwrap();
        let message = Message {
            to: GOD,
            kind: crate::mail::Kind::Message,
            subject: "SHP-1 is ready for review".into(),
            body: "report".into(),
            reply_to: None,
            task: Some("SHP-1".into()),
            interrupt: false,
            about: None,
        };
        let sessions = path.join("projects/shop/sessions");
        let run = crate::dispatch::Run {
            n: 1,
            project: "shop".into(),
            task: Some("SHP-1".into()),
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
            conversation: None,
            not_resumable: None,
            reported_conversation: None,
            ids_kept: false,
            folder: None,
            hook_token: None,
            file: sessions.join("runs/1.toml"),
        };
        crate::dispatch::save(&run).unwrap();
        crate::orchestrate::send(&company, &Sender::Run(Box::new(run)), message, &[]).unwrap();
        let all = arrivals(&company);
        assert_eq!(all.get("channel:launch").map(Vec::len), Some(1));
        assert_eq!(all.get("direct:fern").map(Vec::len), Some(1), "only her reply: {all:?}");
        assert!(!all.contains_key("direct:wren") && !all.contains_key(NOTES));
        // Opened after they came: nothing unread.
        let now = crate::time::now_secs();
        assert_eq!(count(&all["direct:fern"], now), 0);
        assert_eq!(count(&all["direct:fern"], now - 60), 1);
        // The mail waits for you where Needs you and the bell read it, and for its task.
        let waiting = crate::mail::waiting(&path, &crate::mail::Mailbox::God);
        assert_eq!(waiting.iter().map(|mail| mail.task.as_deref()).collect::<Vec<_>>(), [Some("SHP-1")]);
    }

    #[test]
    fn a_message_is_the_task_it_names_else_its_runs() {
        let mail = |from: &str, task: Option<&str>| crate::mail::Mail {
            id: "m1".into(),
            from: from.into(),
            from_name: "Mira".into(),
            to: GOD.into(),
            kind: crate::mail::Kind::Message,
            subject: String::new(),
            body: String::new(),
            reply_to: None,
            task: task.map(str::to_string),
            interrupt: false,
            about: None,
            answered: false,
            at: String::new(),
            file: Default::default(),
            verified: true,
            origin: None,
        };
        let runs = |n: u32| (n == 14).then(|| "OPN-4".to_string());
        assert_eq!(task_of(&mail("worker:mira", Some("OPN-5")), runs).as_deref(), Some("OPN-5"));
        assert_eq!(task_of(&mail("dispatch:14", Some("OPN-5")), runs).as_deref(), Some("OPN-5"), "what it names wins");
        assert_eq!(task_of(&mail("dispatch:14", None), runs).as_deref(), Some("OPN-4"), "its run's task");
        assert_eq!(task_of(&mail("dispatch:14", Some("  ")), runs).as_deref(), Some("OPN-4"));
        assert_eq!(task_of(&mail("dispatch:9", None), runs), None, "a run on no task");
        assert_eq!(task_of(&mail("worker:mira", None), runs), None);
    }

    #[test]
    fn a_bots_task_mail_alone_leaves_its_direct_row_and_dm_empty() {
        // The reported bug: Mira's row showed 1 for "OPN-4 is ready for review", her DM was
        // empty, and opening it cleared the count with the message nowhere to be seen.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("companies/co");
        let fox = path.join("foxes/mira");
        std::fs::create_dir_all(&fox).unwrap();
        std::fs::write(fox.join("fox.toml"), "name = \"Mira\"\nreports_to = \"GOD\"\n").unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        let company = Company::open(&path).unwrap();
        crate::mail::post(&path, &crate::mail::Mailbox::God, crate::mail::NewMail {
            from: "worker:mira".into(),
            from_name: "Mira".into(),
            to: GOD.into(),
            kind: crate::mail::Kind::Done,
            subject: "OPN-4 is ready for review".into(),
            body: "Ranked.".into(),
            reply_to: None,
            task: Some("OPN-4".into()),
            interrupt: false,
            about: None,
        })
        .unwrap();
        assert!(!arrivals(&company).contains_key("direct:mira"), "no Direct badge for task mail");
        assert!(crate::workflow_chat::turns(&path, "mira").is_empty(), "and nothing in her DM to show");
        assert_eq!(crate::mail::waiting(&path, &crate::mail::Mailbox::God).len(), 1, "it waits for Needs you and its task");
    }
}
