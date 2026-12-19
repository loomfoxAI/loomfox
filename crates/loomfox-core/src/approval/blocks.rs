//! Git and macOS blocks as access requests: git couldn't reach a host for a project on a
//! certificate or a sign-in ([`ask_git`]), or macOS kept a bot out of a protected folder
//! ([`ask_macos`]). One open item per project (git) or per bot and project (macOS): a repeat
//! brings it up to date and counts. A fetch that works again closes the git one
//! ([`git_fixed`]); macOS letting Loomfox in closes the macOS one ([`macos_granted`]) and the
//! held run starts again.

use std::path::Path;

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
    let (title, summary) = git_words(problem, &new.host, &new.project_name);
    let said = redact(new.said.trim());
    if let Some(item) = open_of(company, AccessKind::Git, |ask| ask.project.as_deref() == Some(new.project.as_str())) {
        return update(&item, |meta| {
            meta.title = title;
            meta.summary = summary;
            if let Some(ask) = meta.access.as_mut() {
                ask.failures = ask.failures.saturating_add(1);
                ask.problem = problem.as_str().into();
                ask.op = new.op.clone();
                ask.target = new.host.clone();
                if !new.fox.is_empty() {
                    ask.fox = new.fox.clone();
                    ask.task = new.task.clone().or(ask.task.take());
                    ask.why = new.why.clone();
                }
            }
        })
        .map(|item| Some(rewrite_body(item, &said)));
    }
    let ask = AccessRequest {
        kind: AccessKind::Git,
        fox: if new.fox.is_empty() { crate::fox::GOD.to_string() } else { new.fox.clone() },
        agent: "git".into(),
        target: new.host.clone(),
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
        body: said,
        ..NewApproval::default()
    })
    .map(Some)
}

/// Token shapes that are secrets whatever they're next to.
const TOKEN_PREFIXES: [&str; 8] = ["ghp_", "gho_", "ghu_", "ghs_", "github_pat_", "glpat-", "sk-", "xox"];

/// `said` with what could be a secret blanked: a user name or password in a URL
/// (`https://me:pass@host` → `https://***@host`), known token shapes (GitHub, GitLab, OpenAI,
/// Slack) and what follows "Bearer". Git's words go into the company folder.
pub fn redact(said: &str) -> String {
    let mut out = String::with_capacity(said.len());
    let mut bearer = false;
    for word in said.split_inclusive(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '(' | ')' | '<' | '>' | ',')) {
        let end = word.len() - word.chars().last().filter(|c| c.is_whitespace() || matches!(c, '\'' | '"' | '(' | ')' | '<' | '>' | ',')).map_or(0, char::len_utf8);
        let (body, sep) = word.split_at(end);
        if bearer && !body.is_empty() {
            out.push_str("***");
            out.push_str(sep);
            bearer = false;
            continue;
        }
        bearer = body.eq_ignore_ascii_case("bearer") || body.eq_ignore_ascii_case("token");
        let token = |text: &str| {
            let text = text.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
            TOKEN_PREFIXES.iter().any(|prefix| {
                text.strip_prefix(prefix).is_some_and(|rest| {
                    let rest = if *prefix == "xox" { rest.get(2..).unwrap_or_default() } else { rest };
                    rest.len() >= 8
                })
            })
        };
        let redacted = if let Some(at) = body.find("://") {
            let rest = &body[at + 3..];
            let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            match rest[..authority_end].rfind('@') {
                Some(user_end) => format!("{}://***@{}", &body[..at], &rest[user_end + 1..]),
                None => body.to_string(),
            }
        } else if token(body) {
            "***".to_string()
        } else {
            body.to_string()
        };
        out.push_str(&redacted);
        out.push_str(sep);
    }
    out
}

/// The item with git's latest words as its body.
fn rewrite_body(item: Approval, said: &str) -> Approval {
    let said = redact(said);
    let said = said.as_str();
    let Some((meta, _)) = crate::read_regular(&item.file).as_deref().and_then(super::parse_file) else { return item };
    match super::render(&meta, said) {
        Ok(text) if crate::write_atomic(&item.file, text.as_bytes()).is_ok() => Approval { body: said.trim().to_string(), ..item },
        _ => item,
    }
}

/// Git reached the host for `project` again: its request closes.
pub fn git_fixed(company: &Path, project: &str) -> Option<Approval> {
    let item = open_of(company, AccessKind::Git, |ask| ask.project.as_deref() == Some(project))?;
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
        prompt: new.prompt.clone(),
        post: new.post.clone(),
        thread: new.thread.clone(),
        problem: new.folder.clone(),
        ..AccessRequest::default()
    };
    let title = format!("macOS blocked {} from the {} folder in {}", new.name, new.project_name, new.folder);
    let summary = format!(
        "{} is in {}. macOS keeps {} private until you let an app in, and Loomfox hasn't been let in yet. {} couldn't start there.",
        new.project_name, new.path, new.folder, new.name
    );
    if let Some(item) = open_of(company, AccessKind::Macos, |old| old.fox == new.fox && old.project == ask.project) {
        return update(&item, |meta| {
            meta.title = title;
            meta.summary = summary;
            meta.access = Some(ask);
        });
    }
    create(company, &NewApproval {
        kind: Kind::Access,
        title,
        summary,
        requested_by: new.fox.clone(),
        channel: new.channel.clone(),
        project: Some(new.project.clone()).filter(|id| !id.is_empty()),
        task: new.task.clone(),
        access: Some(ask),
        ..NewApproval::default()
    })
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
        assert!(item.body.contains("SSL certificate problem"));
        let again = ask_git(&company, &cert()).unwrap().unwrap();
        assert_eq!(again.n, item.n);
        assert_eq!(again.access.as_ref().unwrap().failures, 2);
        assert!(again.body.contains("SSL certificate problem"));
        // A network that is down raises nothing.
        let down = NewGitAsk { said: "fatal: unable to access 'x': Could not resolve host: github.com".into(), project: "other".into(), ..cert() };
        assert!(ask_git(&company, &down).unwrap().is_none());
        assert!(git_fixed(&company, "forge").is_some());
        assert!(!super::super::get(&company, &item.n.to_string()).unwrap().waiting(time::now_secs()));
        assert!(git_fixed(&company, "forge").is_none());
    }

    #[test]
    fn secrets_in_gits_words_never_reach_the_company_folder() {
        assert_eq!(redact("fatal: unable to access 'https://me:hunter2@github.com/o/n.git/': 403"), "fatal: unable to access 'https://***@github.com/o/n.git/': 403");
        assert_eq!(redact("token ghp_abcdefghijklmnop1234 and glpat-ABCDEFGHIJ12 sk-proj-abcdefghij"), "token *** and *** ***");
        assert_eq!(redact("Authorization: Bearer eyJhbGciOi.x.y\nnext"), "Authorization: Bearer ***\nnext");
        assert_eq!(redact("xoxb-1234567890-abc github_pat_11ABCDEFGH0123456789"), "*** ***");
        assert_eq!(redact("fatal: Could not resolve host: github.com"), "fatal: Could not resolve host: github.com");
        // Stored redacted, on filing and on a repeat.
        let (_dir, company) = company();
        let leak = NewGitAsk { said: "fatal: unable to access 'https://me:hunter2@github.com/o/forge.git/': SSL certificate problem".into(), ..cert() };
        let item = ask_git(&company, &leak).unwrap().unwrap();
        let again = ask_git(&company, &leak).unwrap().unwrap();
        for item in [item, again] {
            let text = std::fs::read_to_string(&item.file).unwrap();
            assert!(!text.contains("hunter2") && text.contains("https://***@github.com"), "{text}");
        }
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
        assert!(macos_granted(&item).unwrap());
        assert!(!macos_granted(&item).unwrap(), "only once");
        assert!(open_macos(&company).is_empty());
    }
}
