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
/// "channel": dir, "post": {...}}`), the only kind so far.
pub(crate) fn keep(meta: &Value, body: &Value) -> Result<(), String> {
    if body["kind"] != "post" {
        return Err("Only posts are kept.".into());
    }
    let session = meta["session"].as_str().filter(|file| !file.is_empty()).ok_or("That session has no record.")?;
    let session = Path::new(session);
    let company = provenance::session_company(session).and_then(|dir| Company::open(&dir)).ok_or("That session isn't in a company.")?;
    let post: Post = serde_json::from_value(body["post"].clone()).map_err(|error| format!("Not a post: {error}"))?;
    let dir = body["channel"].as_str().map(PathBuf::from).ok_or("No channel.")?;
    let channel = channel_at(&company, &dir).ok_or("That channel isn't the session's company's.")?;
    let own = own_author(meta, &company, session)?;
    if post.by != own {
        return Err(format!("A post from this session is kept only as {own}'s."));
    }
    // A post that names a run names this session's own.
    if let Some(said) = post.run
        && dispatch::for_session(&company, session).is_none_or(|run| run.n != said)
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
        let elsewhere = tmp.path().join("companies/other/channels/general");
        std::fs::create_dir_all(&elsewhere).unwrap();
        assert!(super::keep(&ren, &json!({ "kind": "post", "channel": elsewhere, "post": post("a7", "ren") })).is_err());
        assert!(super::keep(&ren, &json!({ "kind": "mail", "channel": general.dir, "post": post("a8", "ren") })).is_err());

        // What the channel shows: ren's own post as Ren; the one written for Kit as unverified.
        let lines: Vec<String> = [&own, &as_kit].iter().map(|post| serde_json::to_string(post).unwrap()).collect();
        std::fs::write(general.messages_file(), format!("{}\n", lines.join("\n"))).unwrap();
        let shown: Vec<(String, String)> = channel::posts(&general).into_iter().map(|post| (post.by, post.by_name)).collect();
        assert_eq!(shown, [("ren".to_string(), "Ren".to_string()), (channel::UNVERIFIED.to_string(), "Kit (unverified)".to_string())]);
    }
}
