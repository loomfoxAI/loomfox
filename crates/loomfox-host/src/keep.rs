//! Keeping what a bot's session wrote as its own (`KEEP`): the host knows which session the
//! caller runs in from the kernel ([`crate::server`]'s `placed`), and keeps a post only when it
//! is by that session's own bot (its description says which, held in the host since it started),
//! in a channel of that session's company. The channel then shows it as the bot's; a post a bot
//! wrote in another's name, or straight into the file, is never kept and reads as unverified.

use std::path::{Path, PathBuf};

use loomfox_core::channel::{self, Post};
use loomfox_core::{Company, dispatch, fox, provenance};
use serde_json::Value;

/// Keeps `body`'s record for the session `meta` describes: a post (`{"kind": "post",
/// "channel": dir, "post": {...}}`), mail (`{"kind": "mail", "company": dir, "mail": {...}}`),
/// a task chat message (`"chat"`), an activity line (`"activity"`) or an approval request
/// (`"request"`). Each is kept only as written by that session's own bot or run, in its company.
pub(crate) fn keep(meta: &Value, body: &Value) -> Result<(), String> {
    let session = meta["session"].as_str().filter(|file| !file.is_empty()).ok_or("That session has no record.")?;
    let session = Path::new(session);
    let company = provenance::session_company(session).and_then(|dir| Company::open(&dir)).ok_or("That session isn't in a company.")?;
    match body["kind"].as_str() {
        Some("post") => keep_post(meta, body, &company, session),
        Some("mail") => keep_mail(meta, body, &company, session),
        Some("chat") => keep_chat(meta, body, &company, session),
        Some("activity") => keep_activity(meta, body, &company, session),
        Some("request") => keep_request(meta, body, &company, session),
        Some("design-reply") => keep_design_reply(meta, body, &company, session),
        _ => Err("Only posts, mail, task chat, activity, approval requests and design replies are kept.".into()),
    }
}

/// Keeps what the command line wrote as you outside every session (the caller's parents, read
/// from the kernel, hold no session host): a post or a message by you whose `origin` says it is
/// from Terminal ([`loomfox_core::activity::TERMINAL`]), in a company's channel or mail. Shown as
/// "You, from Terminal", never as plain you; nothing else is kept from there.
pub(crate) fn keep_terminal(body: &Value) -> Result<(), String> {
    let terminal = Some(loomfox_core::activity::TERMINAL);
    match body["kind"].as_str() {
        Some("post") => {
            let post: Post = serde_json::from_value(body["post"].clone()).map_err(|error| format!("Not a post: {error}"))?;
            if post.by != fox::GOD || post.origin.as_deref() != terminal {
                return Err("Only your own post from Terminal is kept from outside every session.".into());
            }
            let dir = body["channel"].as_str().map(PathBuf::from).ok_or("No channel.")?;
            let name = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let company = provenance::channel_company(&dir, &name).and_then(|dir| Company::open(&dir)).ok_or("That channel isn't a company's.")?;
            let channel = channel_at(&company, &dir).ok_or("That channel isn't a company's.")?;
            channel::keep_vouched(&channel, &post);
            Ok(())
        },
        Some("mail") => {
            let mail: loomfox_core::mail::Mail = serde_json::from_value(body["mail"].clone()).map_err(|error| format!("Not a message: {error}"))?;
            if mail.from != fox::GOD || mail.origin.as_deref() != terminal {
                return Err("Only your own message from Terminal is kept from outside every session.".into());
            }
            // What only the app's messages do (stop a turn, answer one of your conversations)
            // isn't kept from here.
            if mail.interrupt || mail.about.is_some() {
                return Err("A message from Terminal can't stop a turn or answer a conversation.".into());
            }
            let dir = body["company"].as_str().map(PathBuf::from).ok_or("No company.")?;
            let company = Company::open(&dir).ok_or("That isn't a company.")?;
            if !is_company(&company, body["company"].as_str()) {
                return Err("That isn't a company.".into());
            }
            loomfox_core::kept::keep_vouched(loomfox_core::kept::Kind::Mail, &company.path, &mail.id, &loomfox_core::mail::kept_digest(&mail));
            Ok(())
        },
        // A hire you filed from here: asked by you, from Terminal. It still waits for your
        // decision; nothing else is kept from here, and never over a record already there.
        Some("request") => {
            let dir = body["company"].as_str().map(PathBuf::from).ok_or("No company.")?;
            let company = Company::open(&dir).ok_or("That isn't a company.")?;
            if !is_company(&company, body["company"].as_str()) || body["requested_by"].as_str() != Some(loomfox_core::approval::YOU_FROM_TERMINAL) {
                return Err("Only an approval you filed is kept from outside every session.".into());
            }
            let stem = body["stem"].as_str().ok_or("No approval.")?;
            loomfox_core::approval::keep_terminal_request(&company.path, stem)
        },
        _ => Err("From outside every session only your posts, messages and approvals are kept.".into()),
    }
}

/// Whether `dir` is `company`'s own folder.
fn is_company(company: &Company, dir: Option<&str>) -> bool {
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    dir.map(Path::new).and_then(real).is_some_and(|dir| Some(dir) == real(&company.path))
}

/// Mail from the session: sent from its own run (`dispatch:7`), named as that run is.
fn keep_mail(meta: &Value, body: &Value, company: &Company, session: &Path) -> Result<(), String> {
    if !is_company(company, body["company"].as_str()) {
        return Err("That mail isn't the session's company's.".into());
    }
    let mail: loomfox_core::mail::Mail = serde_json::from_value(body["mail"].clone()).map_err(|error| format!("Not a message: {error}"))?;
    own_author(meta, company, session)?;
    let run = dispatch::for_session(company, session).ok_or("That session has no run to send from.")?;
    if run.worker.as_deref() != meta["fox"].as_str().filter(|id| !id.is_empty()) {
        return Err("That session's run is another bot's.".into());
    }
    // Its number is the run file's own word: one another run has too is someone else's.
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if dispatch::list(company).iter().any(|other| other.n == run.n && real(&other.session_file) != real(session)) {
        return Err("That session's run number is another run's.".into());
    }
    let sender = loomfox_core::orchestrate::Sender::Run(Box::new(run.clone()));
    if mail.from != run.handle() || mail.from_name != sender.name(company) {
        return Err(format!("Mail from this session is kept only as {}'s.", run.handle()));
    }
    loomfox_core::kept::keep_vouched(loomfox_core::kept::Kind::Mail, &company.path, &mail.id, &loomfox_core::mail::kept_digest(&mail));
    Ok(())
}

/// A task chat message from the session, on a task of a project in its company, by its own bot
/// or run.
fn keep_chat(meta: &Value, body: &Value, company: &Company, session: &Path) -> Result<(), String> {
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let dir = body["project"].as_str().map(Path::new).and_then(real).ok_or("No project.")?;
    let project = company.projects().into_iter().find(|project| real(&project.path) == Some(dir.clone())).ok_or("That project isn't the session's company's.")?;
    let stem = body["task"].as_str().ok_or("No task.")?;
    let tasks = project.path.join("tasks");
    if stem.contains(['/', '\\']) || !tasks.join(format!("{stem}.md")).is_file() {
        return Err("No such task.".into());
    }
    let message: loomfox_core::task::Message = serde_json::from_value(body["message"].clone()).map_err(|error| format!("Not a message: {error}"))?;
    let own = own_author(meta, company, session)?;
    if message.by != own {
        return Err(format!("Task chat from this session is kept only as {own}'s."));
    }
    let id = loomfox_core::task::chat_id(stem, &message);
    loomfox_core::kept::keep_vouched(loomfox_core::kept::Kind::Chat, &tasks, &id, &loomfox_core::kept::digest(&message));
    Ok(())
}

/// An activity line from the session, in its company, by its own bot or run.
fn keep_activity(meta: &Value, body: &Value, company: &Company, session: &Path) -> Result<(), String> {
    if !is_company(company, body["company"].as_str()) {
        return Err("That activity isn't the session's company's.".into());
    }
    let event: loomfox_core::activity::Event = serde_json::from_value(body["event"].clone()).map_err(|error| format!("Not an activity line: {error}"))?;
    let own = own_author(meta, company, session)?;
    if event.by != own {
        return Err(format!("Activity from this session is kept only as {own}'s."));
    }
    let (id, digest) = loomfox_core::activity::kept_id(&event);
    loomfox_core::kept::keep_vouched(loomfox_core::kept::Kind::Activity, &company.path, &id, &digest);
    Ok(())
}

/// A bot's answer in a design comment's thread (`{"kind": "design-reply", "company": dir,
/// "design": id, "comment": id, "text": "…"}`): written into the design's records here, as the
/// session's own bot (never as you, a run or anyone the body names), on a design of the
/// session's company. Nothing else a bot may do to those records: resolving and picking are the
/// app's.
fn keep_design_reply(meta: &Value, body: &Value, company: &Company, session: &Path) -> Result<(), String> {
    if !is_company(company, body["company"].as_str()) {
        return Err("That design isn't the session's company's.".into());
    }
    let bot = own_author(meta, company, session)?;
    if !company.foxes().iter().any(|fox| fox.id == bot && !fox.pending) {
        return Err("Only a hired bot's own session answers in a design's thread.".into());
    }
    let (Some(id), Some(comment), Some(text)) = (body["design"].as_str(), body["comment"].as_str(), body["text"].as_str()) else {
        return Err("A reply needs a design, a comment and its text.".into());
    };
    let design = loomfox_core::design::open(&company.path, id).ok_or_else(|| format!("No design {id} in this company."))?;
    loomfox_core::design::records::reply(&company.path, &design, comment, loomfox_core::design::Author::Bot(bot), text, Vec::new()).map(|_| ())
}

/// Who asked for an approval the session filed: its own bot or run, on a file that says so.
fn keep_request(meta: &Value, body: &Value, company: &Company, session: &Path) -> Result<(), String> {
    if !is_company(company, body["company"].as_str()) {
        return Err("That approval isn't the session's company's.".into());
    }
    let stem = body["stem"].as_str().ok_or("No approval.")?;
    // Your own agent session (no bot, not a shell tab, started by nothing else) asks as you, as
    // the command line there says (a browser step of yours).
    let yours = meta["launch"] != "shell" && meta["fox"].as_str().unwrap_or_default().is_empty() && meta.get("spawned_by").is_none();
    let own = if yours && body["requested_by"].as_str() == Some(fox::GOD) { fox::GOD.to_string() } else { own_author(meta, company, session)? };
    if body["requested_by"].as_str() != Some(own.as_str()) {
        return Err(format!("An approval from this session is kept only as {own}'s."));
    }
    let kind: loomfox_core::approval::Kind = serde_json::from_value(body["approval_kind"].clone()).map_err(|error| format!("Not an approval kind: {error}"))?;
    loomfox_core::approval::keep_request(&company.path, stem, &own, kind)
}

fn keep_post(meta: &Value, body: &Value, company: &Company, session: &Path) -> Result<(), String> {
    let post: Post = serde_json::from_value(body["post"].clone()).map_err(|error| format!("Not a post: {error}"))?;
    let dir = body["channel"].as_str().map(PathBuf::from).ok_or("No channel.")?;
    let channel = channel_at(company, &dir).ok_or("That channel isn't the session's company's.")?;
    let own = own_author(meta, company, session)?;
    if post.by != own {
        return Err(format!("A post from this session is kept only as {own}'s."));
    }
    // A post that names a run names this session's own.
    if let Some(said) = post.run
        && dispatch::for_session(company, session).is_none_or(|run| run.n != said)
    {
        return Err("A post from this session names only its own run.".into());
    }
    channel::keep_vouched(&channel, &post);
    Ok(())
}

/// Who a post from the session `meta` describes is by: its bot, as the session was started
/// (never a record in the company folder), else its run with no bot (`dispatch:7`). A plain
/// shell is anyone's to type into, so it is no one's. You, Loomfox and a skill's answer are the
/// app's alone to vouch for.
pub(crate) fn own_author(meta: &Value, company: &Company, session: &Path) -> Result<String, String> {
    if meta["launch"] == "shell" {
        return Err("A shell tab is no bot's.".into());
    }
    if meta["spawned_by"]["unknown"] == true {
        return Err("A session started by a caller no one can name is no one's.".into());
    }
    // Another bot's session started it with a program of its own: no bot's.
    if !crate::server::as_its_bot(meta) {
        return Err("A session another bot started is that bot's only when Loomfox built it.".into());
    }
    if let Some(bot) = meta["fox"].as_str().filter(|id| !id.is_empty()) {
        if fox::is_reserved_name(bot) || bot == fox::GOD || bot.starts_with(loomfox_core::notes_skill::BY) {
            return Err("That author is Loomfox's to vouch for.".into());
        }
        return Ok(bot.to_string());
    }
    // A run with no bot is yours only when nothing else started it.
    if meta.get("spawned_by").is_some() {
        return Err("A session another session started is no one's without a bot.".into());
    }
    dispatch::for_session(company, session).filter(|run| run.worker.is_none()).map(|run| run.handle()).ok_or_else(|| "That session is no bot's and no run's.".to_string())
}

/// The channel of `company` whose folder is `dir`: one of its channels, or its notes.
fn channel_at(company: &Company, dir: &Path) -> Option<channel::Channel> {
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let name = dir.file_name()?.to_str()?;
    let found = if provenance::channel_company(dir, name).as_deref().and_then(real) != real(&company.path) {
        return None;
    } else if name == "notes" && dir.parent().and_then(real) == real(&company.path) {
        channel::notes(&company.path)
    } else {
        channel::get(&company.path, name)?
    };
    (real(&found.dir).is_some() && real(&found.dir) == real(dir)).then_some(found)
}

#[cfg(test)]
mod tests {
    use loomfox_core::channel::{self, NewChannel, Post};
    use serde_json::json;

    /// A post is kept as its session's own bot only: never as another bot, you, Loomfox, from a
    /// shell tab, or in another company's channel. Kept, it shows as the bot's; a line a bot
    /// wrote for another reads as unverified, by who it says.
    #[test]
    fn a_session_keeps_posts_only_as_its_own_bot() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("state")).unwrap();
        loomfox_core::git::use_trust_file_on_this_thread(tmp.path().join("state/trusted-repos.toml"));
        let company = tmp.path().join("companies/co");
        for (id, name) in [("ren", "Ren"), ("kit", "Kit")] {
            std::fs::create_dir_all(company.join("foxes").join(id)).unwrap();
            std::fs::write(company.join("foxes").join(id).join("fox.toml"), format!("name = \"{name}\"\nreports_to = \"GOD\"\n")).unwrap();
        }
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        let general = channel::create(&company, &NewChannel { name: "general".into(), ..Default::default() }).unwrap();
        let session = company.join("channels/general/sessions/ren-1.jsonl");
        std::fs::create_dir_all(session.parent().unwrap()).unwrap();
        let ren = json!({ "fox": "ren", "launch": "claude", "session": session });
        let post = |id: &str, by: &str| Post { id: id.into(), by: by.into(), text: format!("from {by}"), ts: "2026-12-27T01:00:00Z".into(), ..Post::default() };
        let keep = |meta: &serde_json::Value, post: &Post| super::keep(meta, &json!({ "kind": "post", "channel": general.dir, "post": post }));

        let own = post("a1", "ren");
        keep(&ren, &own).unwrap();
        let as_kit = post("a2", "kit");
        assert!(keep(&ren, &as_kit).is_err(), "ren's session kept a post as kit");
        for by in [loomfox_core::fox::GOD, channel::LOOMFOX, "dispatch:3"] {
            assert!(keep(&ren, &post("a3", by)).is_err(), "kept as {by}");
        }
        let shell = json!({ "fox": "ren", "launch": "shell", "session": session });
        assert!(keep(&shell, &post("a4", "ren")).is_err(), "a shell tab is anyone's");
        let reserved = json!({ "fox": "loomfox", "launch": "claude", "session": session });
        assert!(keep(&reserved, &post("a5", "loomfox")).is_err());
        let no_bot = json!({ "fox": "", "launch": "claude", "session": session, "spawned_by": { "fox": "ren" } });
        assert!(keep(&no_bot, &post("a6", "dispatch:1")).is_err(), "a run started from a bot's session is no one's");
        let by_unknown = json!({ "fox": "ren", "launch": "claude", "session": session, "spawned_by": { "unknown": true } });
        assert!(keep(&by_unknown, &post("a6b", "ren")).is_err(), "started by a caller no one can name: no one's, whatever bot it says");
        // Kit's session started from Ren's: Kit's only when the session host built it.
        let kit_by_ren = json!({ "fox": "kit", "launch": "claude", "session": session, "spawned_by": { "session": 1, "fox": "ren" } });
        assert!(keep(&kit_by_ren, &post("a6c", "kit")).is_err());
        let built = json!({ "fox": "kit", "launch": "claude", "session": session, "spawned_by": { "session": 1, "fox": "ren", "built": true } });
        keep(&built, &post("a6d", "kit")).unwrap();
        let elsewhere = tmp.path().join("companies/other/channels/general");
        std::fs::create_dir_all(&elsewhere).unwrap();
        assert!(super::keep(&ren, &json!({ "kind": "post", "channel": elsewhere, "post": post("a7", "ren") })).is_err());
        assert!(super::keep(&ren, &json!({ "kind": "mail", "channel": general.dir, "post": post("a8", "ren") })).is_err());
        // A session's own caller asking for you from Terminal is refused like any other you.
        let terminal = |id: &str, by: &str, origin: Option<&str>| Post { origin: origin.map(str::to_string), ..post(id, by) };
        assert!(keep(&ren, &terminal("a9", loomfox_core::fox::GOD, Some(loomfox_core::activity::TERMINAL))).is_err());
        // From outside every session (the server checks the caller's parents first): only you,
        // only said to be from Terminal, only in a company's channel; never a bot, never plain you.
        let outside = |post: &Post| super::keep_terminal(&json!({ "kind": "post", "channel": general.dir, "post": post }));
        assert!(outside(&terminal("b1", loomfox_core::fox::GOD, Some(loomfox_core::activity::TERMINAL))).is_ok());
        assert!(outside(&terminal("b2", loomfox_core::fox::GOD, None)).is_err(), "plain you");
        assert!(outside(&terminal("b3", "ren", Some(loomfox_core::activity::TERMINAL))).is_err(), "a bot");
        assert!(outside(&terminal("b4", channel::LOOMFOX, Some(loomfox_core::activity::TERMINAL))).is_err());
        assert!(super::keep_terminal(&json!({ "kind": "post", "channel": elsewhere, "post": terminal("b5", loomfox_core::fox::GOD, Some(loomfox_core::activity::TERMINAL)) })).is_err(), "no company's");
        assert!(super::keep_terminal(&json!({ "kind": "chat", "post": terminal("b6", loomfox_core::fox::GOD, Some(loomfox_core::activity::TERMINAL)) })).is_err());
        // An approval asked as you from your own agent session (no bot, not a shell tab, started
        // by nothing else) names you; from a shell tab or a session a bot started, it doesn't.
        let mine = loomfox_core::approval::create(&company, &loomfox_core::approval::NewApproval { kind: loomfox_core::approval::Kind::Decision, title: "Use the browser".into(), requested_by: loomfox_core::fox::GOD.into(), ..Default::default() }).unwrap();
        let request = |meta: &serde_json::Value| super::keep(meta, &json!({ "kind": "request", "company": company, "stem": mine.stem, "requested_by": loomfox_core::fox::GOD, "approval_kind": mine.kind }));
        assert!(request(&json!({ "fox": "", "launch": "claude", "session": session })).is_ok());
        assert!(request(&json!({ "fox": "", "launch": "shell", "session": session })).is_err());
        assert!(request(&json!({ "fox": "", "launch": "claude", "session": session, "spawned_by": { "fox": "ren" } })).is_err());
        assert!(request(&ren).is_err(), "a bot's session asks as its bot");

        // From outside every session: only a hire, filed as you from Terminal, kept once.
        let from_here = loomfox_core::approval::YOU_FROM_TERMINAL;
        let filed = loomfox_core::approval::create(&company, &loomfox_core::approval::NewApproval { kind: loomfox_core::approval::Kind::Decision, title: "Hire Mira".into(), requested_by: from_here.into(), ..Default::default() }).unwrap();
        let terminal_request = |stem: &str, by: &str| super::keep_terminal(&json!({ "kind": "request", "company": company, "stem": stem, "requested_by": by }));
        assert!(terminal_request(&filed.stem, from_here).is_err(), "not a hire, and kept already");
        // A hire the command line filed (it keeps nothing itself): kept once from here.
        let text = std::fs::read_to_string(&filed.file).unwrap().replace("kind = \"decision\"", "kind = \"hire\"");
        let stem = "99-hire-mira";
        std::fs::write(filed.file.with_file_name(format!("{stem}.md")), text).unwrap();
        assert!(terminal_request(stem, loomfox_core::fox::GOD).is_err(), "plain you");
        assert!(terminal_request(&mine.stem, from_here).is_err(), "an approval that names someone else");
        terminal_request(stem, from_here).unwrap();
        assert!(terminal_request(stem, from_here).is_err(), "kept once, never over a record");
        let read = loomfox_core::approval::get(&company, "99").unwrap();
        assert_eq!((read.requested_by.as_str(), loomfox_core::approval::requester_words(&read.requested_by).as_deref()), (from_here, Some(channel::YOU_FROM_TERMINAL)));

        // Mail from Terminal: yours, but never one that stops a turn or answers a conversation.
        let mail = |id: &str, interrupt: bool, about: Option<&str>| {
            json!({ "id": id, "from": loomfox_core::fox::GOD, "from_name": "You", "to": "worker:ren", "type": "message", "interrupt": interrupt, "about": about, "at": "2026-12-27T01:00:00Z", "origin": loomfox_core::activity::TERMINAL })
        };
        let send = |mail: &serde_json::Value| super::keep_terminal(&json!({ "kind": "mail", "company": company, "mail": mail }));
        assert!(send(&mail("m1", false, None)).is_ok());
        assert!(send(&mail("m2", true, None)).is_err(), "stops a turn");
        assert!(send(&mail("m3", false, Some("dm:@ren"))).is_err(), "answers a conversation");

        // What the channel shows: ren's own post as Ren; the one written for Kit as unverified.
        let lines: Vec<String> = [&own, &as_kit].iter().map(|post| serde_json::to_string(post).unwrap()).collect();
        std::fs::write(general.messages_file(), format!("{}\n", lines.join("\n"))).unwrap();
        let shown: Vec<(String, String)> = channel::posts(&general).into_iter().map(|post| (post.by, post.by_name)).collect();
        assert_eq!(shown, [("ren".to_string(), "Ren".to_string()), (channel::UNVERIFIED.to_string(), "Kit (unverified)".to_string())]);
    }
}
