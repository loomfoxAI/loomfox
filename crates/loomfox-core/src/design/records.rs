//! A design's records: comments and their threads, which version of each page was picked (Use A),
//! by whom and with which task, what you asked bots to draw, and what you have seen of each page. These are Loomfox's own, kept in its state folder (one JSON file per
//! design, by the company folder's path and the design's random uid), never in the company
//! folder; only the app (or the session host, for a session) writes them. A record file that is missing or
//! can't be read is a design with no comments and nothing picked.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Author, Design, Status};
use crate::record_lock::RecordLock;

/// Everything kept for one design.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Records {
    #[serde(default)]
    pub picked: Vec<Pick>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub asks: Vec<Ask>,
    /// What you have seen of each page, by page id: its versions' and comments' (and replies')
    /// ids. Anything else on the page is new to you ([`Records::unseen`]).
    #[serde(default)]
    pub seen: std::collections::BTreeMap<String, Vec<String>>,
    /// The versions you changed by hand, by page id, then version id: each with its content
    /// after your last hand edit ([`super::content_digest`]). Kept here, not in the version's own
    /// file, so a bot can't claim or hide it, and true only while the content is still that.
    #[serde(default)]
    pub hand_edits: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}

/// You asked a bot to draw versions of some pages, from the app. The bot was sent your words in
/// your direct messages with it ([`super::ask_message`]); what came of it is worked out from the
/// design's versions and the bot's run ([`super::asking::state`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    /// `a1`, `a2`…, in the order they were made.
    pub id: String,
    /// The bot asked, by its id.
    pub bot: String,
    /// Your words.
    pub text: String,
    /// The pages to draw, by id, each with the versions it had when asked: the ones it gets
    /// since are this ask's.
    pub pages: Vec<AskedPage>,
    /// How many versions of each page.
    pub count: u32,
    pub at: String,
    /// What came of sending it, once it was sent.
    #[serde(default)]
    pub sent: Option<Sent>,
    /// For words about one layer of a version: the new version is drawn from that one, which
    /// stays as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<BasedOn>,
}

/// The version an [`Ask`]'s new version starts from, and the layer the words are about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BasedOn {
    pub version: String,
    /// The layer's id (`data-lf-id`).
    pub layer: String,
}

/// A page an [`Ask`] is for, with the versions it had then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedPage {
    pub page: String,
    #[serde(default)]
    pub before: Vec<String>,
}

/// What came of sending an [`Ask`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Sent {
    /// This run of the bot has it (a fresh one, or its open DM session); `message` is your
    /// message's key in the DM ([`crate::turn::message_key`]).
    Run { run: u32, message: Option<String> },
    /// Waiting for your OK on the bot's folder, in Needs you.
    Held { message: Option<String> },
    /// The bot didn't start: why.
    Failed { why: String },
}

impl Ask {
    /// The versions `page` has that it didn't have when this was asked, among `versions` (ids).
    pub fn new_on<'a>(&self, page: &str, versions: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        let Some(asked) = self.pages.iter().find(|asked| asked.page == page) else { return Vec::new() };
        versions.into_iter().filter(|id| !asked.before.iter().any(|before| before == id)).collect()
    }
}

/// A version picked for a page ("Use A").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub page: String,
    pub version: String,
    pub by: Author,
    pub at: String,
    /// The version's content when it was picked ([`super::content_digest`]): a pick whose
    /// version changed since is stale ([`Records::current_pick`]).
    pub digest: String,
    /// The task made to build it, once made: the page is Built when that task is done.
    #[serde(default)]
    pub task: Option<TaskLink>,
}

/// A task, as a pick links to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskLink {
    /// Its project, by id.
    pub project: String,
    /// How commands name it in that project (its number).
    pub key: String,
    /// The company's short id for it (`ALX-4`).
    #[serde(default)]
    pub id: Option<String>,
}

/// Who a comment or a reply of yours went to, and what came of sending it to each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    /// The bot, by id.
    pub bot: String,
    /// None while it is being sent.
    #[serde(default)]
    pub sent: Option<Sent>,
}

/// Where on a version a comment is pinned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Anchor {
    /// On a layer, by its id (`data-lf-id`).
    Layer { layer: String },
    /// On a point of the version, in its own pixels from its top left.
    Point { x: f64, y: f64 },
}

/// A comment on a page, or on one of its versions, with its thread.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    /// `c1`, `c2`…, in the order they were made.
    pub id: String,
    pub page: String,
    /// The version it is on, by id; empty for the page as a whole.
    #[serde(default)]
    pub version: String,
    /// Where on the version; None for the whole version (or page).
    #[serde(default)]
    pub anchor: Option<Anchor>,
    pub author: Author,
    pub text: String,
    pub created: String,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default)]
    pub replies: Vec<Reply>,
    /// The bots it was sent to.
    #[serde(default)]
    pub to: Vec<Delivery>,
    /// Files you sent with it, as kept for the first bot it went to ([`attached`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<std::path::PathBuf>,
}

/// An answer in a comment's thread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    /// The comment's id and `-r1`, `-r2`…
    pub id: String,
    pub author: Author,
    pub text: String,
    pub created: String,
    /// The bots a reply of yours was sent to.
    #[serde(default)]
    pub to: Vec<Delivery>,
    /// Files you sent with it ([`attached`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<std::path::PathBuf>,
}

impl Records {
    /// Whether `version` of `page` is as your last hand edit left it: a version changed since
    /// (by a bot, or anything else writing its file) no longer says you edited it.
    pub fn edited_by_you(&self, design: &Design, page: &str, version: &str) -> bool {
        let Some(kept) = self.hand_edits.get(page).and_then(|versions| versions.get(version)) else { return false };
        let now = design.page(page).and_then(|found| found.version(version)).and_then(super::content_digest);
        now.as_deref() == Some(kept.as_str())
    }

    /// Exploring until a version is picked; Picked while a pick is current (its version as it
    /// was picked); Built once the task made for a current pick is done (`done` says, by link).
    pub fn status_with(&self, design: &Design, done: impl Fn(&TaskLink) -> bool) -> Status {
        let current: Vec<&Pick> = design.pages.iter().filter_map(|page| self.current_pick(design, &page.id)).collect();
        if current.iter().any(|pick| pick.task.as_ref().is_some_and(&done)) {
            Status::Built
        } else if !current.is_empty() {
            Status::Picked
        } else {
            Status::Exploring
        }
    }

    /// [`Records::status_with`], with each task read from `company`'s projects ([`task_done`]).
    pub fn status(&self, company: &Path, design: &Design) -> Status {
        self.status_with(design, |link| task_done(company, link))
    }

    /// The ids on `page` you haven't seen: its ready versions and the comments and replies not
    /// yours, none of them in [`Records::seen`]. The page as a whole counts once you've seen it.
    pub fn unseen(&self, design: &Design, page: &str) -> Vec<String> {
        let seen = self.seen.get(page);
        let new = |id: &str| seen.is_none_or(|seen| !seen.iter().any(|each| each == id));
        let yours = |author: &Author| matches!(author, Author::Person(id) if id == crate::fox::GOD);
        let mut out: Vec<String> = Vec::new();
        if let Some(found) = design.page(page) {
            out.extend(found.versions.iter().filter(|version| version.state == super::VersionState::Ready && new(&version.id)).map(|version| version.id.clone()));
        }
        for comment in self.comments.iter().filter(|comment| comment.page == page) {
            if !yours(&comment.author) && new(&comment.id) {
                out.push(comment.id.clone());
            }
            out.extend(comment.replies.iter().filter(|reply| !yours(&reply.author) && new(&reply.id)).map(|reply| reply.id.clone()));
        }
        out
    }

    /// The pick for `page` while its version is still as it was picked.
    pub fn current_pick(&self, design: &Design, page: &str) -> Option<&Pick> {
        let pick = self.picked_for(page)?;
        let version = design.page(page)?.version(&pick.version)?;
        (super::content_digest(version).as_deref() == Some(pick.digest.as_str())).then_some(pick)
    }

    /// The version picked for `page`, if any, current or not.
    pub fn picked_for(&self, page: &str) -> Option<&Pick> {
        self.picked.iter().find(|choice| choice.page == page)
    }

    /// The comments not resolved yet, in order.
    pub fn open_comments(&self) -> impl Iterator<Item = &Comment> {
        self.comments.iter().filter(|comment| !comment.resolved)
    }
}

/// Whether the task `link` names is done in `company` (archived or not); false when it isn't
/// there or can't be read.
pub fn task_done(company: &Path, link: &TaskLink) -> bool {
    if !super::plain_id(&link.project) {
        return false;
    }
    let project = crate::Project::open(company.join("projects").join(&link.project));
    crate::task::get(&project, &[], &link.key).is_ok_and(|task| task.status == crate::task::TaskStatus::Done)
}

/// The folder every design's records are in (see [`file`]): what the app watches for a bot's
/// reply the session host wrote.
pub fn dir() -> Option<PathBuf> {
    crate::git::state_file("designs")
}

/// Where `design`'s records are for the company in folder `company`: `designs/` in the state
/// folder, by a hash of the company folder's path (so a company restored at its path keeps
/// them), then the design's id and uid (so a design made again under its id starts afresh).
/// None for a design with no uid (one made by hand): it keeps no records.
pub fn file(company: &Path, design: &Design) -> Option<PathBuf> {
    let uid = &design.uid;
    if !super::plain_id(&design.id) || uid.len() != 16 || !uid.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    // The company folder's real path, so the app and the session host (which may reach it by
    // another, a link or `/tmp` for `/private/tmp`) find the same file.
    let company = std::fs::canonicalize(company).unwrap_or_else(|_| company.to_path_buf());
    // FNV-1a: stable across runs, unlike the std hasher.
    let hash = company.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    Some(crate::git::state_file("designs")?.join(format!("{hash:016x}")).join(format!("{}-{uid}.json", design.id)))
}

/// `design`'s records; empty when there are none, or they can't be read ([`try_read`] says).
pub fn read(company: &Path, design: &Design) -> Records {
    try_read(company, design).unwrap_or_default()
}

/// `design`'s records: empty when it has none yet, an error when they are there but can't be
/// read.
pub fn try_read(company: &Path, design: &Design) -> Result<Records, String> {
    let Some(file) = file(company, design) else { return Ok(Records::default()) };
    match std::fs::symlink_metadata(&file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Records::default()),
        Err(error) => return Err(format!("Can't read the design's comments: {error}")),
        Ok(_) => {},
    }
    let text = crate::read_regular(&file).ok_or("Can't read the design's comments.")?;
    serde_json::from_str(&text).map_err(|error| format!("The design's comments can't be read: {error}"))
}

/// Changes `design`'s records under their lock and writes them back. Only a process that vouches
/// (the app, the session host) writes records.
fn change<T>(company: &Path, design: &Design, edit: impl FnOnce(&mut Records) -> Result<T, String>) -> Result<T, String> {
    if !crate::channel::vouching() {
        return Err("Only the Loomfox app keeps a design's comments and picks.".into());
    }
    let file = file(company, design).ok_or("That design has no place for its records.")?;
    let dir = file.parent().ok_or("That design has no place for its records.")?;
    std::fs::create_dir_all(dir).map_err(|error| format!("Nothing was saved: {error}"))?;
    let _lock = RecordLock::take(&file, "A design")?;
    let mut records = try_read(company, design)?;
    let out = edit(&mut records)?;
    let text = serde_json::to_string_pretty(&records).map_err(|error| error.to_string())?;
    crate::write_atomic(&file, text.as_bytes()).map_err(|error| format!("Nothing was saved: {error}"))?;
    Ok(out)
}

/// A new comment, before it has an id.
#[derive(Clone, Debug, PartialEq)]
pub struct NewComment {
    pub page: String,
    /// Empty for the page as a whole.
    pub version: String,
    pub anchor: Option<Anchor>,
    pub author: Author,
    pub text: String,
    /// The bots it is sent to, by id.
    pub to: Vec<String>,
}

/// The longest a comment or a reply may be, in characters.
pub const MOST_CHARS: usize = 8_000;

/// `text` kept as words: control characters (other than newlines) taken out, then trimmed.
fn clean_text(text: &str, what: &str) -> Result<String, String> {
    let text = super::plain_text(text).trim().to_string();
    if text.is_empty() {
        return Err(format!("A {what} needs some text."));
    }
    if text.chars().count() > MOST_CHARS {
        return Err(format!("A {what} can be {MOST_CHARS} characters at most."));
    }
    Ok(text)
}

fn deliveries(to: Vec<String>) -> Vec<Delivery> {
    let mut out: Vec<Delivery> = Vec::new();
    for bot in to {
        if super::plain_id(&bot) && !out.iter().any(|each| each.bot == bot) {
            out.push(Delivery { bot, sent: None });
        }
    }
    out
}

/// Adds a comment to `design`; returns it with its id.
pub fn comment(company: &Path, design: &Design, new: NewComment) -> Result<Comment, String> {
    let text = clean_text(&new.text, "comment")?;
    if let Some(Anchor::Layer { layer }) = &new.anchor
        && !super::html::well_formed(layer)
    {
        return Err(format!("{layer:?} is not a layer id."));
    }
    let page = design.page(&new.page).ok_or_else(|| format!("No page {} in {}.", new.page, design.id))?;
    if !new.version.is_empty() && page.version(&new.version).is_none() {
        return Err(format!("No version {} on page {}.", new.version, page.id));
    }
    change(company, design, |records| {
        let n = records.comments.iter().filter_map(|comment| comment.id.strip_prefix('c')?.parse::<u32>().ok()).max().unwrap_or(0) + 1;
        let comment = Comment {
            id: format!("c{n}"),
            page: new.page,
            version: new.version,
            anchor: new.anchor,
            author: new.author,
            text,
            created: crate::time::now(),
            resolved: false,
            replies: Vec::new(),
            to: deliveries(new.to),
            files: Vec::new(),
        };
        records.comments.push(comment.clone());
        Ok(comment)
    })
}

/// Answers comment `id` in its thread, sending it to the bots `to` (by id).
pub fn reply(company: &Path, design: &Design, id: &str, author: Author, text: &str, to: Vec<String>) -> Result<Reply, String> {
    let text = clean_text(text, "reply")?;
    change(company, design, |records| {
        let comment = records.comments.iter_mut().find(|comment| comment.id == id).ok_or_else(|| format!("No comment {id}."))?;
        let reply = Reply { id: format!("{id}-r{}", comment.replies.len() + 1), author, text, created: crate::time::now(), to: deliveries(to), files: Vec::new() };
        comment.replies.push(reply.clone());
        Ok(reply)
    })
}

/// Notes the files sent with your comment or reply `id` (`c1`, `c1-r2`), as they were kept.
pub fn attached(company: &Path, design: &Design, id: &str, files: Vec<std::path::PathBuf>) -> Result<(), String> {
    change(company, design, |records| {
        let (comment, reply) = id.split_once("-r").map_or((id, None), |(comment, _)| (comment, Some(id)));
        let found = records.comments.iter_mut().find(|each| each.id == comment).ok_or_else(|| format!("No comment {comment}."))?;
        match reply {
            None => found.files = files,
            Some(reply) => found.replies.iter_mut().find(|each| each.id == reply).ok_or_else(|| format!("No reply {reply}."))?.files = files,
        }
        Ok(())
    })
}

/// Notes what came of sending comment or reply `id` (`c1`, `c1-r2`) to `bot`.
pub fn delivered(company: &Path, design: &Design, id: &str, bot: &str, sent: Sent) -> Result<(), String> {
    change(company, design, |records| {
        let (comment, reply) = id.split_once("-r").map_or((id, None), |(comment, _)| (comment, Some(id)));
        let found = records.comments.iter_mut().find(|each| each.id == comment).ok_or_else(|| format!("No comment {comment}."))?;
        let to = match reply {
            None => &mut found.to,
            Some(reply) => &mut found.replies.iter_mut().find(|each| each.id == reply).ok_or_else(|| format!("No reply {reply}."))?.to,
        };
        let delivery = to.iter_mut().find(|each| each.bot == bot).ok_or_else(|| format!("{id} wasn't sent to {bot}."))?;
        delivery.sent = Some(sent);
        Ok(())
    })
}

/// Notes that you have seen `ids` on `page`, with what you had seen before. Writes nothing when
/// they were all seen already.
pub fn mark_seen(company: &Path, design: &Design, page: &str, ids: &[String]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    change(company, design, |records| {
        let seen = records.seen.entry(page.to_string()).or_default();
        for id in ids {
            if !seen.contains(id) {
                seen.push(id.clone());
            }
        }
        Ok(())
    })
}

/// Marks comment `id` resolved, or open again.
pub fn resolve(company: &Path, design: &Design, id: &str, resolved: bool) -> Result<(), String> {
    change(company, design, |records| {
        let comment = records.comments.iter_mut().find(|comment| comment.id == id).ok_or_else(|| format!("No comment {id}."))?;
        comment.resolved = resolved;
        Ok(())
    })
}

/// Picks `version` for `page` (Use A), in place of any pick before (and its task link). With
/// `expect`, only while the version's content is still that digest (what you were shown).
pub fn pick(company: &Path, design: &Design, page: &str, version: &str, by: Author, expect: Option<&str>) -> Result<Pick, String> {
    let found = design.page(page).ok_or_else(|| format!("No page {page} in {}.", design.id))?;
    let picked = found.version(version).ok_or_else(|| format!("No version {version} on page {page}."))?;
    if picked.state != super::VersionState::Ready {
        return Err(format!("Version {} isn't ready.", picked.label));
    }
    let digest = super::content_digest(picked).ok_or_else(|| format!("Version {} can't be read.", picked.label))?;
    if expect.is_some_and(|expect| expect != digest) {
        return Err(format!("Version {} changed while you looked: look again before you use it.", picked.label));
    }
    change(company, design, |records| {
        records.picked.retain(|choice| choice.page != page);
        let choice = Pick { page: page.into(), version: version.into(), by, at: crate::time::now(), digest, task: None };
        records.picked.push(choice.clone());
        Ok(choice)
    })
}

/// Links the task made to build `page`'s pick of `version`, only while that pick stands and the
/// version is still `expect` (its digest when picked and now).
pub fn link_task(company: &Path, design: &Design, page: &str, version: &str, expect: &str, task: TaskLink) -> Result<(), String> {
    let now = design.page(page).and_then(|found| found.version(version)).and_then(super::content_digest);
    if now.as_deref() != Some(expect) {
        return Err(format!("Version {version} changed since it was picked: look again before you use it."));
    }
    change(company, design, |records| {
        let pick = records.picked.iter_mut().find(|choice| choice.page == page && choice.version == version).ok_or_else(|| format!("Version {version} isn't picked for page {page}."))?;
        if pick.digest != expect {
            return Err(format!("Version {version} changed since it was picked: look again before you use it."));
        }
        pick.task = Some(task);
        Ok(())
    })
}

/// What you asked, before it is sent: the pages by id.
#[derive(Clone, Debug, PartialEq)]
pub struct NewAsk {
    pub bot: String,
    pub text: String,
    pub pages: Vec<String>,
    pub count: u32,
    /// Words about one layer: (version, layer). The ask is then for one new version of that
    /// page, drawn from that version.
    pub based_on: Option<(String, String)>,
}

/// The most versions one ask may be for, per page.
pub const MOST_VERSIONS: u32 = 6;

/// Keeps what you asked `design`'s bot to draw, before it is sent; returns it with its id.
pub fn ask(company: &Path, design: &Design, new: NewAsk) -> Result<Ask, String> {
    let text = new.text.trim().to_string();
    if text.is_empty() {
        return Err("Say what to draw.".into());
    }
    if !super::plain_id(&new.bot) {
        return Err("Pick a bot to draw it.".into());
    }
    if new.pages.is_empty() {
        return Err("Pick a page to draw.".into());
    }
    if !(1..=MOST_VERSIONS).contains(&new.count) {
        return Err(format!("Ask for 1 to {MOST_VERSIONS} versions."));
    }
    let mut pages = Vec::new();
    for id in &new.pages {
        let page = design.page(id).ok_or_else(|| format!("No page {id} in {}.", design.id))?;
        if !pages.iter().any(|asked: &AskedPage| asked.page == page.id) {
            pages.push(AskedPage { page: page.id.clone(), before: page.versions.iter().map(|version| version.id.clone()).collect() });
        }
    }
    let based_on = match new.based_on {
        None => None,
        Some((version, layer)) => {
            let [asked] = pages.as_slice() else { return Err("Words about one layer are for one page.".into()) };
            let page = design.page(&asked.page).ok_or_else(|| format!("No page {} in {}.", asked.page, design.id))?;
            let found = page.version(&version).ok_or_else(|| format!("No version {version} on page {}.", page.id))?;
            if found.state != super::VersionState::Ready {
                return Err(format!("Version {} isn't ready to draw from.", found.label));
            }
            if !super::html::well_formed(&layer) || !super::layers(found).iter().any(|each| each.id == layer) {
                return Err(format!("Version {} has no layer {layer}.", found.label));
            }
            Some(BasedOn { version: found.id.clone(), layer })
        },
    };
    let count = if based_on.is_some() { 1 } else { new.count };
    change(company, design, |records| {
        let n = records.asks.iter().filter_map(|ask| ask.id.strip_prefix('a')?.parse::<u32>().ok()).max().unwrap_or(0) + 1;
        let ask = Ask { id: format!("a{n}"), bot: new.bot, text, pages, count, at: crate::time::now(), sent: None, based_on };
        records.asks.push(ask.clone());
        Ok(ask)
    })
}

/// A hand edit of `version` of `page`, under the records' lock: notes that you edited it, as
/// `digest` (its content once `write` has run), then runs `write`. When the mark can't be
/// saved, `write` never runs; when `write` fails, the records go back as they were.
pub fn hand_edit(company: &Path, design: &Design, page: &str, version: &str, digest: String, write: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    if !crate::channel::vouching() {
        return Err("Only the Loomfox app keeps a design's comments and picks.".into());
    }
    let file = file(company, design).ok_or("That design has no place for its records.")?;
    let dir = file.parent().ok_or("That design has no place for its records.")?;
    std::fs::create_dir_all(dir).map_err(|error| format!("Nothing was saved: {error}"))?;
    let _lock = RecordLock::take(&file, "A design")?;
    let before = crate::read_regular(&file);
    let mut records = try_read(company, design)?;
    records.hand_edits.entry(page.to_string()).or_default().insert(version.to_string(), digest);
    let text = serde_json::to_string_pretty(&records).map_err(|error| error.to_string())?;
    crate::write_atomic(&file, text.as_bytes()).map_err(|error| format!("Nothing was saved: {error}"))?;
    if let Err(error) = write() {
        let undone = match &before {
            Some(text) => crate::write_atomic(&file, text.as_bytes()).map_err(|error| error.to_string()),
            None => std::fs::remove_file(&file).map_err(|error| error.to_string()),
        };
        return Err(match undone {
            Ok(()) => error,
            Err(why) => format!("{error} Its edit mark couldn't be taken back: {why}"),
        });
    }
    Ok(())
}

/// Notes what came of sending ask `id`.
pub fn sent(company: &Path, design: &Design, id: &str, sent: Sent) -> Result<(), String> {
    change(company, design, |records| {
        let ask = records.asks.iter_mut().find(|ask| ask.id == id).ok_or_else(|| format!("No ask {id}."))?;
        ask.sent = Some(sent);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot(id: &str) -> Author {
        Author::Bot(id.into())
    }

    fn design() -> (tempfile::TempDir, std::path::PathBuf, Design) {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("projects/booking")).unwrap();
        let new = super::super::NewDesign { name: "Booking".into(), project: "booking".into(), created_from: None, first_page: Some("Checkout".into()) };
        let design = super::super::create(&company, new).unwrap();
        for html in ["<p>A</p>", "<p>B</p>"] {
            let draft = super::super::Draft { target: super::super::Target::Next, html, assets: None, title: None, author: bot("fern") };
            super::super::save_version(&company, &design.id, "checkout", draft).unwrap();
        }
        let design = super::super::open(&company, &design.id).unwrap();
        (dir, company, design)
    }

    /// Records kept before edits were marked by their content (a bare list of versions) still
    /// load, with no version marked.
    #[test]
    fn records_with_the_old_edit_list_still_load() {
        let old: Records = serde_json::from_str(r#"{"comments":[],"edited":{"page-1":["a"]}}"#).unwrap();
        assert!(old.hand_edits.is_empty());
    }

    #[test]
    fn comments_threads_and_choices_round_trip() {
        let (_dir, company, booking) = design();
        assert_eq!(read(&company, &booking), Records::default());
        assert_eq!(read(&company, &booking).status(&company, &booking), Status::Exploring);

        let first = comment(&company, &booking, NewComment {
            page: "checkout".into(),
            version: "a".into(),
            anchor: Some(Anchor::Layer { layer: "hero".into() }),
            author: Author::Person(crate::fox::GOD.into()),
            text: "  Bigger button  ".into(),
            to: vec!["fern".into(), "fern".into(), "../x".into()],
        })
        .unwrap();
        assert_eq!((first.id.as_str(), first.text.as_str()), ("c1", "Bigger button"));
        assert_eq!(first.to, [Delivery { bot: "fern".into(), sent: None }], "each bot once, ids only");
        let second = comment(&company, &booking, NewComment {
            page: "checkout".into(),
            version: "b".into(),
            anchor: Some(Anchor::Point { x: 12.5, y: 40.0 }),
            author: bot("fern"),
            text: "Here?".into(),
            to: Vec::new(),
        })
        .unwrap();
        assert_eq!(second.id, "c2");
        let answer = reply(&company, &booking, "c1", bot("fern"), "Done in B", Vec::new()).unwrap();
        assert_eq!(answer.id, "c1-r1");
        let yours = reply(&company, &booking, "c1", Author::Person(crate::fox::GOD.into()), "Thanks @Fern", vec!["fern".into()]).unwrap();
        delivered(&company, &booking, "c1", "fern", Sent::Run { run: 3, message: None }).unwrap();
        delivered(&company, &booking, &yours.id, "fern", Sent::Held { message: None }).unwrap();
        assert!(delivered(&company, &booking, "c1", "reed", Sent::Held { message: None }).is_err(), "not sent to Reed");
        resolve(&company, &booking, "c2", true).unwrap();
        // A page-wide comment; a version that isn't there is refused.
        let page_wide = NewComment { page: "checkout".into(), version: String::new(), anchor: None, author: bot("fern"), text: "Whole page".into(), to: Vec::new() };
        assert!(comment(&company, &booking, NewComment { version: "q".into(), ..page_wide.clone() }).is_err());
        assert_eq!(comment(&company, &booking, page_wide).unwrap().id, "c3");
        pick(&company, &booking, "checkout", "a", Author::Person(crate::fox::GOD.into()), None).unwrap();
        pick(&company, &booking, "checkout", "b", Author::Person(crate::fox::GOD.into()), None).unwrap();

        let records = read(&company, &booking);
        assert_eq!(records.status(&company, &booking), Status::Picked);
        assert_eq!(records.picked.len(), 1, "one pick per page");
        assert_eq!(records.picked_for("checkout").map(|choice| choice.version.as_str()), Some("b"));
        assert_eq!(records.open_comments().map(|comment| comment.id.as_str()).collect::<Vec<_>>(), ["c1", "c3"]);
        assert_eq!(records.comments[0].replies[0].text, "Done in B");
        assert_eq!(records.comments[0].to[0].sent, Some(Sent::Run { run: 3, message: None }));
        assert_eq!(records.comments[0].replies[1].to[0].sent, Some(Sent::Held { message: None }));
        assert_eq!(records.comments[1].anchor, Some(Anchor::Point { x: 12.5, y: 40.0 }));

        // New to you: the ready versions and what isn't yours, until marked seen.
        assert_eq!(records.unseen(&booking, "checkout"), ["a", "b", "c1-r1", "c2", "c3"]);
        mark_seen(&company, &booking, "checkout", &records.unseen(&booking, "checkout")).unwrap();
        assert!(read(&company, &booking).unseen(&booking, "checkout").is_empty());

        // A picked version changed by hand is no longer the pick.
        std::fs::write(booking.page("checkout").unwrap().version("b").unwrap().html_path(), "<p>Changed</p>").unwrap();
        assert!(read(&company, &booking).current_pick(&booking, "checkout").is_none());
        assert_eq!(read(&company, &booking).status(&company, &booking), Status::Exploring);
        // Only a ready version that is there can be picked.
        assert!(pick(&company, &booking, "checkout", "q", Author::Person(crate::fox::GOD.into()), None).is_err());
        assert!(pick(&company, &booking, "nope", "a", Author::Person(crate::fox::GOD.into()), None).is_err());
        // Only as you were shown it.
        assert!(pick(&company, &booking, "checkout", "a", Author::Person(crate::fox::GOD.into()), Some("old")).is_err());
        let drawing = super::super::start_version(&company, &booking.id, "checkout", None, bot("fern")).unwrap();
        let booking = super::super::open(&company, &booking.id).unwrap();
        assert!(pick(&company, &booking, "checkout", &drawing.id, Author::Person(crate::fox::GOD.into()), None).is_err());

        // Built once the task made for the current pick is done; Picked again after a new pick.
        let picked = pick(&company, &booking, "checkout", "b", Author::Person(crate::fox::GOD.into()), None).unwrap();
        let digest = picked.digest.clone();
        let project = crate::Project::open(company.join("projects/booking"));
        let task = crate::task::create(&project, &crate::task::NewTask { title: "Build B".into(), ..Default::default() }).unwrap();
        let link = TaskLink { project: "booking".into(), key: task.key.clone(), id: task.id.clone() };
        let a = super::super::content_digest(booking.page("checkout").unwrap().version("a").unwrap()).unwrap();
        assert!(link_task(&company, &booking, "checkout", "a", &a, link.clone()).is_err(), "A isn't the pick");
        assert!(link_task(&company, &booking, "checkout", "b", "old", link.clone()).is_err(), "not as picked");
        link_task(&company, &booking, "checkout", "b", &digest, link.clone()).unwrap();
        assert_eq!(read(&company, &booking).status(&company, &booking), Status::Picked, "the task is still to do");
        crate::task::set_status(&project, &task, crate::task::TaskStatus::Done).unwrap();
        assert!(task_done(&company, &link));
        assert_eq!(read(&company, &booking).status(&company, &booking), Status::Built);
        assert!(!task_done(&company, &TaskLink { project: "../booking".into(), ..link.clone() }));
        pick(&company, &booking, "checkout", "b", Author::Person(crate::fox::GOD.into()), None).unwrap();
        assert_eq!(read(&company, &booking).status(&company, &booking), Status::Picked, "a new pick has no task yet");

        // A version changed after its pick doesn't get a task linked.
        let html = booking.page("checkout").unwrap().version("b").unwrap().html_path();
        let before = std::fs::read_to_string(&html).unwrap();
        let picked = pick(&company, &booking, "checkout", "b", Author::Person(crate::fox::GOD.into()), None).unwrap();
        std::fs::write(&html, "<p>Changed after the pick</p>").unwrap();
        assert!(link_task(&company, &booking, "checkout", "b", &picked.digest, link.clone()).is_err());
        std::fs::write(&html, before).unwrap();

        // Kept in the state folder, not in the company's.
        let file = file(&company, &booking).unwrap();
        assert!(file.is_file() && !file.starts_with(&company), "{}", file.display());
    }

    #[test]
    fn refuses_empty_text_odd_layers_and_unknown_comments() {
        let (_dir, company, d) = design();
        let new = |text: &str, layer: &str| NewComment {
            page: "checkout".into(),
            version: "a".into(),
            anchor: Some(Anchor::Layer { layer: layer.into() }),
            author: bot("fern"),
            text: text.into(),
            to: Vec::new(),
        };
        assert!(comment(&company, &d, new(" ", "hero")).is_err());
        assert!(comment(&company, &d, new("x", "\"><script>")).is_err());
        assert!(comment(&company, &d, new(&"x".repeat(MOST_CHARS + 1), "hero")).is_err());
        assert!(comment(&company, &d, NewComment { page: "nope".into(), ..new("x", "hero") }).is_err());
        assert!(reply(&company, &d, "c9", bot("fern"), "x", Vec::new()).is_err());
        assert!(file(&company, &Design { id: "../escape".into(), ..d.clone() }).is_none());
        assert!(file(&company, &Design { uid: String::new(), ..d.clone() }).is_none(), "no uid, no records");

        // Made again under the same id, a design starts with no records.
        let old = d.clone();
        comment(&company, &old, new("Kept", "hero")).unwrap();
        std::fs::remove_dir_all(&old.path).unwrap();
        let again = super::super::create(&company, super::super::NewDesign { name: "Booking".into(), project: "booking".into(), created_from: None, first_page: None }).unwrap();
        assert_eq!(again.id, old.id);
        assert!(read(&company, &again).comments.is_empty());
    }
}
