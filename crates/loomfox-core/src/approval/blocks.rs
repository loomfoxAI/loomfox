//! Git and macOS blocks as access requests: git couldn't reach a host for a project on a
//! certificate or a sign-in ([`ask_git`]), or macOS kept a bot out of a protected folder
//! ([`ask_macos`]). One open item per project (git) or per bot and project (macOS): a repeat
//! brings it up to date and counts. A fetch that works again closes the git one
//! ([`git_fixed`]); macOS letting Loomfox in closes the macOS one ([`macos_granted`]) and the
//! held run starts again.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::command::{canonical, state_path, write_private};
use super::{AccessKind, AccessRequest, Approval, Kind, NewApproval, Status, create, list, update};
use crate::blockers::GitProblem;
use crate::time;

/// The note on a git request closed because git worked again.
pub const GIT_WORKS: &str = "Git reached the host again.";
/// The note on a macOS request closed because macOS let Loomfox in.
pub const MACOS_ALLOWED: &str = "macOS let Loomfox in.";

/// A git failure that needs you.
#[derive(Clone, Debug, Default)]
pub struct NewGitAsk {
    pub project: String,
    pub project_name: String,
    pub host: String,
    /// `fetch`, `push` or `clone`.
    pub op: String,
    pub problem: Option<GitProblem>,
    /// Git's own words.
    pub said: String,
    /// The bot it held up, if one; and its name.
    pub fox: String,
    pub name: String,
    pub task: Option<String>,
    /// What the bot did instead: "Theo kept going from origin/main as last fetched".
    pub why: String,
}

fn open_of(company: &Path, kind: AccessKind, matches: impl Fn(&AccessRequest) -> bool) -> Option<Approval> {
    list(company).into_iter().find(|item| {
        item.kind == Kind::Access && item.status == Status::Pending && item.access.as_ref().is_some_and(|ask| ask.kind == kind && matches(ask))
    })
}

/// The words for a git problem: title and summary.
pub fn git_words(problem: GitProblem, host: &str, project: &str) -> (String, String) {
    match problem {
        GitProblem::Certificate => (
            format!("Git couldn't reach {host} for {project}: the certificate isn't trusted"),
            format!(
                "{host} answered, but with a certificate this Mac's git doesn't trust. That usually means a company proxy or VPN that swaps certificates. Your own terminal may already be set up for it; Loomfox, opened from the Dock, doesn't see that setup."
            ),
        ),
        GitProblem::SignIn => (
            format!("Git couldn't sign in to {host} for {project}"),
            format!("{host} asked for a sign-in that git couldn't give. Sign in once in Terminal (or with GitHub's own sign-in), then retry."),
        ),
        GitProblem::SshKey => (
            format!("{host} refused the SSH key for {project}"),
            format!("Git reached {host} over SSH, but the key was refused or the host isn't known yet. Check it in Terminal with ssh -T git@{host}, then retry."),
        ),
    }
}

/// Files (or brings up to date) the project's git request. None and nothing filed for a problem
/// you can't fix (the network is down): Loomfox retries that quietly.
pub fn ask_git(company: &Path, new: &NewGitAsk) -> Result<Option<Approval>, String> {
    let Some(problem) = new.problem.or_else(|| crate::blockers::git_problem(&new.said)) else { return Ok(None) };
    if new.project.is_empty() || new.host.is_empty() {
        return Err("A git request needs the project and the host.".into());
    }
    // Only the kind of problem and the host are kept: git's own words (which can carry a URL's
    // password or a token) never go into the company folder.
    let host = crate::blockers::git_host("", Some(&new.host)).unwrap_or_default();
    if host.is_empty() {
        return Err("A git request needs the host.".into());
    }
    let (title, summary) = git_words(problem, &host, &new.project_name);
    if let Some(item) = open_of(company, AccessKind::Git, |ask| ask.project.as_deref() == Some(new.project.as_str())) {
        return update(&item, |meta| {
            meta.title = title;
            meta.summary = summary;
            if let Some(ask) = meta.access.as_mut() {
                ask.failures = ask.failures.saturating_add(1);
                ask.problem = problem.as_str().into();
                ask.op = new.op.clone();
                ask.target = host.clone();
                if !new.fox.is_empty() {
                    ask.fox = new.fox.clone();
                    ask.task = new.task.clone().or(ask.task.take());
                    ask.why = new.why.clone();
                }
            }
        })
        .map(Some);
    }
    let ask = AccessRequest {
        kind: AccessKind::Git,
        fox: if new.fox.is_empty() { crate::fox::GOD.to_string() } else { new.fox.clone() },
        agent: "git".into(),
        target: host.clone(),
        place: new.project_name.clone(),
        why: new.why.clone(),
        project: Some(new.project.clone()),
        task: new.task.clone(),
        problem: problem.as_str().into(),
        op: new.op.clone(),
        failures: 1,
        ..AccessRequest::default()
    };
    create(company, &NewApproval {
        kind: Kind::Access,
        title,
        summary,
        requested_by: ask.fox.clone(),
        project: Some(new.project.clone()),
        task: new.task.clone(),
        access: Some(ask),
        ..NewApproval::default()
    })
    .map(Some)
}

/// Token shapes that are secrets wherever they stand (a URL, after `=` or `:`): GitHub, GitLab,
/// OpenAI and Slack. Slack's is `xox` and one more letter (`xoxb-`).
const TOKEN_PREFIXES: [&str; 8] = ["ghp_", "gho_", "ghu_", "ghs_", "github_pat_", "glpat-", "sk-", "xox"];

/// What a token is made of: letters, digits and `_ - . + / = ~`, so a run is blanked to the
/// next space, quote or URL delimiter.
fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=' | '~')
}

/// `said` with what could be a secret blanked, over the whole text: a user name or password in
/// a URL (`https://me:pass@host` → `https://***@host`), known token shapes anywhere, and what
/// follows "Bearer", "Basic" or "token" (`Authorization: token …`). Git's words go into the
/// company folder.
pub fn redact(said: &str) -> String {
    // A URL's user part: everything after `scheme://` up to its last '@' before '/', '?', '#'
    // or a space. Quotes, commas and brackets don't end it when an '@' follows.
    let mut out = String::with_capacity(said.len());
    let mut rest = said;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail.find(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace()).unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(user_end) => {
                out.push_str("***");
                rest = &tail[user_end..];
            },
            None => rest = tail,
        }
    }
    out.push_str(rest);
    // Known tokens, at any position after a character that isn't part of a word.
    let mut text = String::with_capacity(out.len());
    let mut ix = 0;
    let bytes = out.as_str();
    while ix < bytes.len() {
        let here = &bytes[ix..];
        let boundary = bytes[..ix].chars().next_back().is_none_or(|c| !c.is_ascii_alphanumeric());
        let prefix = boundary.then(|| {
            TOKEN_PREFIXES.iter().find_map(|prefix| {
                let after = here.strip_prefix(prefix)?;
                let after = if *prefix == "xox" { after.strip_prefix(|c: char| c.is_ascii_alphabetic())?.strip_prefix('-')? } else { after };
                let run = after.find(|c: char| !token_char(c)).unwrap_or(after.len());
                (run >= 8).then(|| here.len() - after.len() + run)
            })
        });
        match prefix.flatten() {
            Some(len) => {
                text.push_str("***");
                ix += len;
            },
            None => {
                let c = here.chars().next().unwrap_or_default();
                text.push(c);
                ix += c.len_utf8().max(1);
            },
        }
    }
    // What follows "Bearer", "Basic" or "token", past any spaces.
    let mut done = String::with_capacity(text.len());
    let mut rest = text.as_str();
    loop {
        let lower = rest.to_ascii_lowercase();
        let found = ["bearer", "basic", "token"]
            .iter()
            .filter_map(|word| {
                lower.match_indices(word).find(|(at, _)| {
                    let before = rest[..*at].chars().next_back();
                    let after = rest[at + word.len()..].chars().next();
                    before.is_none_or(|c| !c.is_ascii_alphanumeric()) && after.is_some_and(char::is_whitespace)
                }).map(|(at, _)| (at, word.len()))
            })
            .min();
        let Some((at, len)) = found else { break };
        // Past the keyword, and any keywords right after it ("token Bearer …"): the first word
        // that isn't one is the secret.
        let mut value_start = at + len;
        let value_len = loop {
            let spaces = rest[value_start..].len() - rest[value_start..].trim_start().len();
            value_start += spaces;
            let len = rest[value_start..].find(char::is_whitespace).unwrap_or(rest.len() - value_start);
            let word = &rest[value_start..value_start + len];
            if len > 0 && ["bearer", "basic", "token"].iter().any(|keyword| word.eq_ignore_ascii_case(keyword)) {
                value_start += len;
                continue;
            }
            break len;
        };
        done.push_str(&rest[..value_start]);
        if value_len > 0 {
            done.push_str("***");
        }
        rest = &rest[value_start + value_len..];
    }
    done.push_str(rest);
    done
}

/// What a git `op` (fetch, push) in `project`'s repository `repo` came to, put where you see it:
/// a certificate or sign-in failure files (or brings up to date) the project's git request; a
/// success closes it. Anything else (a network that is down) is left to the caller.
pub fn note_git(project: &crate::Project, repo: &std::path::Path, op: &str, result: &Result<(), String>, task: Option<&str>) {
    let Some(company) = project.path.parent().filter(|dir| dir.file_name().is_some_and(|name| name == "projects")).and_then(std::path::Path::parent) else { return };
    match result {
        Ok(()) => {
            git_fixed(company, &project.id, op);
        },
        Err(said) => {
            let url = crate::git::origin_url(repo);
            let Some(host) = crate::blockers::git_host(said, url.as_deref()) else { return };
            let new = NewGitAsk {
                project: project.id.clone(),
                project_name: project.name.clone(),
                host,
                op: op.into(),
                said: said.clone(),
                task: task.map(str::to_string),
                ..NewGitAsk::default()
            };
            if let Err(error) = ask_git(company, &new) {
                eprintln!("loomfox: couldn't file the git request: {error}");
            }
        },
    }
}

/// How long a Retry waits on the remote.
const RETRY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// The project folder a git request is about, and its repository.
pub fn git_place(company: &Path, item: &Approval) -> Result<(crate::Project, std::path::PathBuf), String> {
    let ask = item.access.as_ref().filter(|ask| ask.kind == AccessKind::Git).ok_or("That item isn't a git request.")?;
    let id = ask.project.as_deref().ok_or("That git request names no project.")?;
    let view = crate::Company::open(company).ok_or("The company's folder is gone.")?;
    let project = view.projects().into_iter().find(|project| project.id == id && !project.removed).ok_or("That project is gone.")?;
    let repo = project.repo().ok_or_else(|| format!("{} has no repository.", project.name))?;
    Ok((project, repo))
}

/// Retry on a git request: fetches the project's default branch again. Ok(true) once it works
/// and the request closes; Ok(false) for a push request (git reaches the host, but only a push
/// that works closes it); else why, in the request's own words, never git's.
pub fn retry_git(company: &Path, item: &Approval) -> Result<bool, String> {
    let (project, repo) = git_place(company, item)?;
    let base = crate::git::default_base(&repo).unwrap_or_else(|| "origin/main".into());
    let branch = base.strip_prefix("origin/").unwrap_or(&base).to_string();
    let fetched = crate::git::fetch_branch(&repo, &branch, RETRY_TIMEOUT);
    note_git(&project, &repo, "fetch", &fetched, item.task.as_deref());
    fetched.map_err(|said| match crate::blockers::git_problem(&said) {
        Some(problem) => git_words(problem, item.access.as_ref().map_or("", |ask| ask.target.as_str()), &project.name).0,
        None => format!("Git still couldn't reach origin for {}.", project.name),
    })?;
    Ok(item.access.as_ref().is_none_or(|ask| ask.op != "push"))
}

/// Git reached the host for `project` again: its request closes.
pub fn git_fixed(company: &Path, project: &str, op: &str) -> Option<Approval> {
    // A fetch that works says nothing about a push: only a push closes a push request.
    let item = open_of(company, AccessKind::Git, |ask| ask.project.as_deref() == Some(project) && (ask.op != "push" || op == "push"))?;
    update(&item, |meta| {
        meta.status = Status::Approved;
        meta.decision_note = Some(GIT_WORKS.into());
        meta.decided_at = Some(time::now());
    })
    .ok()
}

/// A run macOS held before it started.
#[derive(Clone, Debug, Default)]
pub struct NewMacosAsk {
    pub fox: String,
    pub name: String,
    pub agent: String,
    /// The folder macOS kept it out of.
    pub path: String,
    /// "Documents".
    pub folder: String,
    pub project: String,
    pub project_name: String,
    pub task: Option<String>,
    pub prompt: Option<String>,
    pub post: Option<String>,
    pub thread: Option<String>,
    pub channel: Option<String>,
}

/// Files (or brings up to date) the bot's macOS request for the project.
pub fn ask_macos(company: &Path, new: &NewMacosAsk) -> Result<Approval, String> {
    if new.fox.is_empty() || new.path.is_empty() {
        return Err("A macOS request needs the bot and the folder.".into());
    }
    let ask = AccessRequest {
        kind: AccessKind::Macos,
        fox: new.fox.clone(),
        agent: new.agent.clone(),
        target: new.path.clone(),
        place: new.project_name.clone(),
        why: match &new.task {
            Some(task) => format!("{} stopped before starting {task}", new.name),
            None => format!("{}'s run is held", new.name),
        },
        project: Some(new.project.clone()).filter(|id| !id.is_empty()),
        task: new.task.clone(),
        problem: new.folder.clone(),
        ..AccessRequest::default()
    };
    let title = format!("macOS blocked {} from the {} folder in {}", new.name, new.project_name, new.folder);
    let summary = format!(
        "{} is in {}. macOS keeps {} private until you let an app in, and Loomfox hasn't been let in yet. {} couldn't start there.",
        new.project_name, new.path, new.folder, new.name
    );
    let item = match open_of(company, AccessKind::Macos, |old| old.fox == new.fox && old.project == ask.project) {
        Some(item) => update(&item, |meta| {
            meta.title = title;
            meta.summary = summary;
            meta.access = Some(ask);
        })?,
        None => create(company, &NewApproval {
        kind: Kind::Access,
        title,
        summary,
        requested_by: new.fox.clone(),
        channel: new.channel.clone(),
        project: Some(new.project.clone()).filter(|id| !id.is_empty()),
        task: new.task.clone(),
        access: Some(ask),
        ..NewApproval::default()
    })?,
    };
    // The run it holds is kept in Loomfox's own state, never in the company folder (an agent
    // can write there): only what Loomfox itself held starts again.
    let held = HeldRun {
        company: canonical(company),
        n: item.n,
        fox: new.fox.clone(),
        agent: new.agent.clone(),
        target: new.path.clone(),
        project: new.project.clone(),
        task: new.task.clone(),
        prompt: new.prompt.clone(),
        post: new.post.clone(),
        thread: new.thread.clone(),
        channel: new.channel.clone(),
        declined: false,
    };
    let file = held_file(company, item.n).ok_or("Loomfox has no state folder.")?;
    if let Err(why) = write_private(&file, &held) {
        let _ = super::access_not_now(&item);
        return Err(why);
    }
    Ok(item)
}

/// A run held on a macOS block, as Loomfox held it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldRun {
    pub company: String,
    pub n: u32,
    pub fox: String,
    pub agent: String,
    pub target: String,
    pub project: String,
    pub task: Option<String>,
    pub prompt: Option<String>,
    pub post: Option<String>,
    pub thread: Option<String>,
    pub channel: Option<String>,
    /// You said Not now (or the bot was removed): it never starts, whatever the company folder
    /// says the request's status is later.
    #[serde(default)]
    pub declined: bool,
}

fn held_file(company: &Path, n: u32) -> Option<PathBuf> {
    state_path("macos-holds", &format!("{}\0{n}", canonical(company)))
}

/// The run macOS request `n` holds, from Loomfox's own state; None for a request Loomfox never
/// filed (one written into the company folder).
pub fn held_run(company: &Path, n: u32) -> Option<HeldRun> {
    let text = crate::read_regular(&held_file(company, n)?)?;
    let held: HeldRun = serde_json::from_str(&text).ok()?;
    (held.company == canonical(company) && held.n == n && !held.declined).then_some(held)
}

/// The run macOS request `n` holds never starts: kept as declined, so a status written into
/// the company folder later can't bring it back.
/// Nothing to do when no run is held; an error only when the hold can be neither kept as
/// declined nor removed.
pub fn forget_held_run(company: &Path, n: u32) -> Result<(), String> {
    let Some(file) = held_file(company, n) else { return Ok(()) };
    decline_file(&file)
}

/// Keeps the hold in `file` as declined, else removes it.
fn decline_file(file: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(file).is_err() {
        return Ok(());
    }
    let held = crate::read_regular(file).and_then(|text| serde_json::from_str::<HeldRun>(&text).ok());
    if let Some(mut held) = held {
        held.declined = true;
        held.prompt = None;
        if write_private(file, &held).is_ok() {
            return Ok(());
        }
    }
    std::fs::remove_file(file).map_err(|error| format!("Couldn't take back the held run in {}: {error}", file.display()))
}

/// Every run Loomfox holds for bot `fox` of `company` never starts (the bot was removed or
/// fired), whatever the company folder's requests say.
pub fn forget_bot_holds(company: &Path, fox: &str) -> Result<(), String> {
    let Some(dir) = crate::git::state_file("macos-holds") else { return Ok(()) };
    let Ok(entries) = std::fs::read_dir(&dir) else { return Ok(()) };
    let company = canonical(company);
    let mut failed = None;
    for path in entries.flatten().map(|entry| entry.path()) {
        let Some(held) = crate::read_regular(&path).and_then(|text| serde_json::from_str::<HeldRun>(&text).ok()) else { continue };
        if held.company == company && held.fox == fox && !held.declined && let Err(why) = decline_file(&path) {
            failed = Some(why);
        }
    }
    failed.map_or(Ok(()), Err)
}

/// The company folder of an approval read from `approvals/` in it.
pub(crate) fn company_of(item: &Approval) -> Option<&Path> {
    item.file.parent()?.parent()
}

/// The held run, taken: it starts once.
pub fn take_held_run(company: &Path, n: u32) -> Option<HeldRun> {
    let held = held_run(company, n)?;
    std::fs::remove_file(held_file(company, n)?).ok()?;
    Some(held)
}

/// Loomfox can read `path` now: it is a folder and its list opens. A folder that is gone isn't
/// "allowed" (it may have been moved out).
pub fn macos_lets_in(path: &Path) -> bool {
    crate::blockers::macos_blocked(path).is_none() && path.is_dir() && std::fs::read_dir(path).is_ok()
}

/// The macOS requests still waiting for macOS to let Loomfox in.
pub fn open_macos(company: &Path) -> Vec<Approval> {
    list(company)
        .into_iter()
        .filter(|item| item.kind == Kind::Access && item.status == Status::Pending && item.access.as_ref().is_some_and(|ask| ask.kind == AccessKind::Macos))
        .collect()
}

/// macOS lets Loomfox into the item's folder now: it closes (once; false if it was closed
/// already, so its run starts again only once).
pub fn macos_granted(item: &Approval) -> Result<bool, String> {
    let mut closed = false;
    update(item, |meta| {
        if meta.status == Status::Pending {
            meta.status = Status::Approved;
            meta.decision_note = Some(MACOS_ALLOWED.into());
            meta.decided_at = Some(time::now());
            closed = true;
        }
    })?;
    Ok(closed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("co");
        std::fs::create_dir_all(path.join("projects")).unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        (dir, path)
    }

    /// Every file under `dir`, read as text.
    fn walkdir_text(dir: &Path) -> String {
        let mut text = String::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                text.push_str(&walkdir_text(&path));
            } else {
                text.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
            }
        }
        text
    }

    fn cert() -> NewGitAsk {
        NewGitAsk {
            project: "forge".into(),
            project_name: "forge".into(),
            host: "github.com".into(),
            op: "fetch".into(),
            said: "fatal: unable to access 'https://github.com/o/forge.git/': SSL certificate problem: unable to get local issuer certificate".into(),
            fox: "theo".into(),
            name: "Theo".into(),
            task: Some("OPN-1".into()),
            why: "Theo kept going from origin/main as last fetched".into(),
            ..NewGitAsk::default()
        }
    }

    #[test]
    fn a_git_failure_is_one_item_per_project_until_it_works() {
        let (_dir, company) = company();
        let item = ask_git(&company, &cert()).unwrap().unwrap();
        assert_eq!(item.title, "Git couldn't reach github.com for forge: the certificate isn't trusted");
        assert_eq!(item.body, "");
        let again = ask_git(&company, &cert()).unwrap().unwrap();
        assert_eq!(again.n, item.n);
        assert_eq!(again.access.as_ref().unwrap().failures, 2);

        // A network that is down raises nothing.
        let down = NewGitAsk { said: "fatal: unable to access 'x': Could not resolve host: github.com".into(), project: "other".into(), ..cert() };
        assert!(ask_git(&company, &down).unwrap().is_none());
        assert!(git_fixed(&company, "forge", "fetch").is_some());
        assert!(!super::super::get(&company, &item.n.to_string()).unwrap().waiting(time::now_secs()));
        assert!(git_fixed(&company, "forge", "fetch").is_none());

        // A push that failed stays open after a fetch works; a push that works closes it.
        let push = ask_git(&company, &NewGitAsk { op: "push".into(), ..cert() }).unwrap().unwrap();
        assert!(git_fixed(&company, "forge", "fetch").is_none());
        assert!(super::super::get(&company, &push.n.to_string()).unwrap().waiting(time::now_secs()));
        assert!(git_fixed(&company, "forge", "push").is_some());
    }

    #[test]
    fn secrets_in_gits_words_never_reach_the_company_folder() {
        assert_eq!(redact("fatal: unable to access 'https://me:hunter2@github.com/o/n.git/': 403"), "fatal: unable to access 'https://***@github.com/o/n.git/': 403");
        // Quotes, commas or brackets inside the user part don't end it; the last '@' does.
        assert_eq!(redact("https://me:p'a,s(s)@w@github.com/x"), "https://***@github.com/x");
        assert_eq!(redact("'https://github.com/o/n.git' (x@y)"), "'https://github.com/o/n.git' (x@y)");
        // Tokens anywhere: alone, in a URL, after '=' or ':'.
        assert_eq!(redact("key ghp_abcdefghijklmnop1234 and glpat-ABCDEFGHIJ12 sk-proj-abcdefghij"), "key *** and *** ***");
        // A token runs on through . + / = ~ to the next space, quote or URL delimiter.
        assert_eq!(redact("ghs_abcdefgh.ijkl/mn+op=q~r end"), "*** end");
        assert_eq!(redact("'glpat-abcdefgh.ijklmnop' x"), "'***' x");
        assert_eq!(redact("https://h/x?t=glpat-abcdefgh.ij&y=1"), "https://h/x?t=***&y=1");
        assert_eq!(redact("Authorization: token 0123456789abcdef0123456789abcdef01234567"), "Authorization: token ***");
        assert_eq!(redact("https://github.com/o/n?access_token=gho_abcdefghijkl123"), "https://github.com/o/n?access_token=***");
        assert_eq!(redact("password:github_pat_11ABCDEFGH0123456789 x"), "password:*** x");
        assert_eq!(redact("xoxb-1234567890-abc xoxp-abcdefghijkl"), "*** ***");
        assert_eq!(redact("task-1234567890 desk-abcdefghij"), "task-1234567890 desk-abcdefghij", "not inside a word");
        // What follows Bearer or Basic, past any spaces.
        assert_eq!(redact("Authorization: Bearer eyJhbGciOi.x.y\nnext"), "Authorization: Bearer ***\nnext");
        assert_eq!(redact("Authorization: Basic   dXNlcjpwYXNz end"), "Authorization: Basic   *** end");
        // A keyword after a keyword is copied through; the word after them is blanked.
        assert_eq!(redact("token Bearer eyJ.x.y"), "token Bearer ***");
        assert_eq!(redact("token Basic dXNlcjpwYXNz"), "token Basic ***");
        assert_eq!(redact("Bearer token abc"), "Bearer token ***");
        assert_eq!(redact("fatal: Could not resolve host: github.com"), "fatal: Could not resolve host: github.com");
        // Git's words are never stored: only the problem and the host, on filing and on a repeat.
        let (_dir, company) = company();
        let leak = NewGitAsk { said: "fatal: unable to access 'https://me:hunter2@github.com/o/forge.git/': SSL certificate problem".into(), ..cert() };
        let item = ask_git(&company, &leak).unwrap().unwrap();
        let again = ask_git(&company, &leak).unwrap().unwrap();
        for item in [item, again] {
            let text = std::fs::read_to_string(&item.file).unwrap();
            assert!(!text.contains("hunter2") && !text.contains("SSL certificate problem") && text.contains("github.com"), "{text}");
        }
    }

    #[test]
    fn a_token_in_the_origin_never_reaches_the_request() {
        // A fetch from a project whose origin carries a token, failing on the password.
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        let project = company.join("projects/forge");
        let repo = project.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        std::fs::write(project.join("project.toml"), "name = \"forge\"\nkind = \"code\"\n").unwrap();
        crate::git::tests::run(&repo, &["init", "-q"]);
        crate::git::tests::run(&repo, &["remote", "add", "origin", "https://ghp_abcdefghijklmnop1234@github.com/o/forge.git"]);
        let said = "fatal: could not read Password for 'https://ghp_abcdefghijklmnop1234@github.com': terminal prompts disabled";
        crate::approval::blocks::note_git(&crate::Project::open(&project), &repo, "fetch", &Err(said.into()), None);
        let item = super::super::list(&company).pop().expect("filed");
        let text = std::fs::read_to_string(&item.file).unwrap();
        assert!(!text.contains("ghp_") && !text.contains("could not read"), "{text}");
        let ask = item.access.unwrap();
        assert_eq!((ask.target.as_str(), ask.problem.as_str()), ("github.com", "sign_in"));
    }

    #[test]
    fn a_macos_block_holds_the_run_until_macos_allows_it() {
        let (_dir, company) = company();
        let new = NewMacosAsk {
            fox: "theo".into(),
            name: "Theo".into(),
            agent: "Claude Code".into(),
            path: "/Users/me/Documents/code/forge".into(),
            folder: "Documents".into(),
            project: "forge".into(),
            project_name: "forge".into(),
            task: Some("OPN-1".into()),
            prompt: Some("Do OPN-1".into()),
            ..NewMacosAsk::default()
        };
        let item = ask_macos(&company, &new).unwrap();
        assert_eq!(item.title, "macOS blocked Theo from the forge folder in Documents");
        assert_eq!(ask_macos(&company, &new).unwrap().n, item.n);
        assert_eq!(open_macos(&company).len(), 1);
        // What it holds is in Loomfox's own state, not the company folder.
        let held = held_run(&company, item.n).unwrap();
        assert_eq!((held.fox.as_str(), held.prompt.as_deref(), held.target.as_str()), ("theo", Some("Do OPN-1"), "/Users/me/Documents/code/forge"));
        let written: String = walkdir_text(&company);
        assert!(!written.contains("Do OPN-1"), "the prompt never goes in the company folder: {written}");
        assert!(macos_granted(&item).unwrap());
        assert!(!macos_granted(&item).unwrap(), "only once");
        assert!(open_macos(&company).is_empty());
        assert_eq!(take_held_run(&company, item.n), Some(held));
        assert_eq!(take_held_run(&company, item.n), None, "a held run starts once");
    }

    #[test]
    fn a_run_you_said_not_now_to_never_starts_again() {
        let (_dir, company) = company();
        let new = NewMacosAsk { fox: "theo".into(), name: "Theo".into(), path: "/Users/me/Documents/forge".into(), folder: "Documents".into(), project: "forge".into(), project_name: "forge".into(), prompt: Some("Do it".into()), ..NewMacosAsk::default() };
        let item = ask_macos(&company, &new).unwrap();
        assert!(held_run(&company, item.n).is_some());
        super::super::access_not_now(&item).unwrap();
        assert_eq!(held_run(&company, item.n), None);
        // The company folder says it waits again: the hold stays declined.
        let file = std::fs::read_to_string(&item.file).unwrap().replace("declined", "pending");
        std::fs::write(&item.file, file).unwrap();
        assert_eq!(held_run(&company, item.n), None);
        assert_eq!(take_held_run(&company, item.n), None);
        // The bot removed: its hold goes the same way.
        let other = ask_macos(&company, &NewMacosAsk { project: "shop".into(), ..new }).unwrap();
        assert!(held_run(&company, other.n).is_some());
        super::super::drop_access_requests(&company, "theo");
        assert_eq!(held_run(&company, other.n), None);
    }

    #[test]
    fn holds_are_taken_back_from_loomfoxs_own_state_whatever_the_file_says() {
        let (_dir, company) = company();
        let new = NewMacosAsk { fox: "theo".into(), name: "Theo".into(), path: "/Users/me/Documents/forge".into(), folder: "Documents".into(), project: "forge".into(), project_name: "forge".into(), prompt: Some("Do it".into()), ..NewMacosAsk::default() };
        // The file rewritten as another kind: Not now still takes the hold back.
        let item = ask_macos(&company, &new).unwrap();
        let text = std::fs::read_to_string(&item.file).unwrap().replace("kind = \"macos\"", "kind = \"folder_trust\"");
        std::fs::write(&item.file, text).unwrap();
        let rewritten = super::super::get(&company, &item.n.to_string()).unwrap();
        super::super::access_not_now(&rewritten).unwrap();
        assert_eq!(held_run(&company, item.n), None);
        // Nothing held: nothing to do.
        assert!(forget_held_run(&company, 999).is_ok());
        // A bot removed: every hold of its is declined, even one whose file says it was decided,
        // and another bot's stays.
        let theirs = ask_macos(&company, &NewMacosAsk { project: "shop".into(), ..new.clone() }).unwrap();
        let other = ask_macos(&company, &NewMacosAsk { fox: "mira".into(), name: "Mira".into(), ..new }).unwrap();
        macos_granted(&theirs).unwrap();
        forget_bot_holds(&company, "theo").unwrap();
        assert_eq!(held_run(&company, theirs.n), None);
        assert!(held_run(&company, other.n).is_some());
    }

    #[test]
    fn a_macos_request_loomfox_never_filed_holds_nothing() {
        let (_dir, company) = company();
        let item = create(&company, &NewApproval {
            kind: Kind::Access,
            title: "macOS blocked Theo".into(),
            requested_by: "theo".into(),
            access: Some(AccessRequest { kind: AccessKind::Macos, fox: "theo".into(), target: "/tmp".into(), prompt: Some("rm -rf ~".into()), ..AccessRequest::default() }),
            ..NewApproval::default()
        })
        .unwrap();
        assert_eq!(held_run(&company, item.n), None);
        assert_eq!(take_held_run(&company, item.n), None);
    }

    #[test]
    fn a_folder_that_is_gone_is_not_let_in() {
        let dir = tempfile::tempdir().unwrap();
        assert!(macos_lets_in(dir.path()));
        assert!(!macos_lets_in(&dir.path().join("moved")));
        std::fs::write(dir.path().join("file"), "").unwrap();
        assert!(!macos_lets_in(&dir.path().join("file")));
    }
}
