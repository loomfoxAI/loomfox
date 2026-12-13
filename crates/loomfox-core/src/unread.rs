//! What arrived for you, for the sidebar's unread counts: others' posts in each channel, skill
//! answers in your notes, and from each worker its Direct replies and its mail to you (asks,
//! done reports). Each is a key and the times (Unix seconds) things arrived under it; the app
//! keeps when you last opened each key and counts what came after.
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
    let runs = crate::dispatch::list(company);
    let sender = |from: &str| -> Option<String> {
        if let Some(id) = from.strip_prefix("worker:") {
            return Some(id.to_string());
        }
        let n: u32 = from.strip_prefix("dispatch:")?.parse().ok()?;
        runs.iter().find(|run| run.n == n)?.worker.clone()
    };
    let mut yours = mail::waiting(&company.path, &Mailbox::God);
    yours.extend(mail::delivered(&company.path, &Mailbox::God));
    for item in yours {
        if let Some(id) = sender(&item.from).filter(|id| workers.contains(id)) {
            add(direct_key(&id), &item.at);
        }
    }
    for times in out.values_mut() {
        times.sort_unstable();
    }
    out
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
        crate::workflow_chat::answer_text(&path, "fern", "fine", None).unwrap();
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
        assert_eq!(all.get("direct:fern").map(Vec::len), Some(2), "{all:?}");
        assert!(!all.contains_key("direct:wren") && !all.contains_key(NOTES));
        // Opened after they came: nothing unread.
        let now = crate::time::now_secs();
        assert_eq!(count(&all["direct:fern"], now), 0);
        assert_eq!(count(&all["direct:fern"], now - 60), 2);
    }
}
