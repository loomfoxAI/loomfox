//! A task's pull request on GitHub, through the user's own `gh` and its sign-in: Loomfox stores
//! no token. [`open`] pushes the task's branch and runs `gh pr create`; [`view`] reads its number,
//! state and checks; [`sync`] marks the task Done once GitHub merged it.
//!
//! `LOOMFOX_GH` names the `gh` to run (tests use a stand-in); otherwise it is looked for on PATH
//! and where Homebrew puts it, as an app opened from the Finder has a short PATH.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::git;
use crate::Project;
use crate::project::ProjectKind;
use crate::task::{self, Task, TaskStatus};

/// How long one `gh` call may take before it is stopped.
const GH_TIMEOUT: Duration = Duration::from_secs(60);

/// What to do without `gh`, or signed out.
pub const SET_UP: &str =
    "Pull requests go through GitHub's gh: install it (brew install gh), then sign in with gh auth login.";

/// Where a pull request is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Draft,
    Merged,
    Closed,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Open => "open",
            State::Draft => "draft",
            State::Merged => "merged",
            State::Closed => "closed",
        }
    }
}

/// Its CI checks, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Checks {
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
}

impl Checks {
    pub fn total(self) -> u32 {
        self.passed + self.failed + self.pending
    }

    /// "checks 3/4 passed", "1 check failed", "checks running": nothing without checks.
    pub fn words(self) -> Option<String> {
        if self.total() == 0 {
            return None;
        }
        Some(if self.failed > 0 {
            format!("{} of {} checks failed", self.failed, self.total())
        } else if self.pending > 0 {
            format!("checks running, {}/{} passed", self.passed, self.total())
        } else {
            format!("checks {}/{} passed", self.passed, self.total())
        })
    }
}

/// A pull request as GitHub reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pr {
    pub number: u32,
    pub url: String,
    pub state: State,
    pub checks: Checks,
    /// The commit GitHub merged it as.
    pub merge_commit: Option<String>,
}

impl Pr {
    /// For a tight spot: "PR #12 · checks 3/4", "PR #12 · 1 failed", "PR #12 · merged".
    pub fn short(&self) -> String {
        let checks = self.checks;
        let tail = match self.state {
            State::Open if checks.failed > 0 => format!("{} failed", checks.failed),
            State::Open if checks.total() > 0 => format!("checks {}/{}", checks.passed, checks.total()),
            state => state.label().to_string(),
        };
        format!("PR #{} · {tail}", self.number)
    }

    /// "PR #12 · open · checks 3/4 passed".
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("PR #{}", self.number), self.state.label().to_string()];
        if matches!(self.state, State::Open | State::Draft) {
            parts.extend(self.checks.words());
        }
        parts.join(" · ")
    }
}

/// The `gh` to run, if there is one.
pub fn gh() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os("LOOMFOX_GH").filter(|named| !named.is_empty()) {
        return Some(PathBuf::from(named));
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    if cfg!(unix) {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    }
    let names = crate::platform::executable_names("gh");
    dirs.iter()
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| names.iter().map(|name| dir.join(name)).find(|candidate| crate::platform::is_executable(candidate)))
}

/// `owner/name` of a github.com URL (`https://github.com/o/n.git`, `git@github.com:o/n`,
/// `ssh://git@github.com/o/n`), both parts plain names; None for anything else.
pub fn github_repo(url: &str) -> Option<String> {
    let url = url.trim();
    let path = ["https://github.com/", "ssh://git@github.com/", "git@github.com:"]
        .iter()
        .find_map(|prefix| url.strip_prefix(prefix))?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let plain = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['.', '-'])
            && part.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
    };
    (plain(owner) && plain(name)).then(|| format!("{owner}/{name}"))
}

/// What to tell someone whose origin isn't on GitHub (the URL itself isn't repeated: it can
/// hold a token).
pub const NOT_GITHUB: &str = "Pull requests go through GitHub, and this repository's origin isn't a github.com repository.";

/// The task's repository on GitHub, `owner/name`, from its origin.
fn repo_slug(repo: &Path) -> Result<String, String> {
    let url = git::origin_url(repo).ok_or("This repository has no origin remote to push to.")?;
    github_repo(&url).ok_or_else(|| NOT_GITHUB.to_string())
}

/// Runs `gh args…`, its output; a plain error otherwise. Never inside the repository: gh runs
/// git, which would read the repository's config (an untrusted one can name programs), so it
/// runs in an empty folder of its own, is told the repository with `--repo`, and gets the
/// hardened git config ([`git::hardened_env`], with `repo`'s own overrides when it isn't
/// trusted) in its environment.
fn run_gh(gh: &Path, repo: Option<&Path>, args: &[&str]) -> Result<String, String> {
    use std::io::Read;
    let neutral = tempfile::Builder::new().prefix("loomfox-gh").tempdir().map_err(|error| format!("Couldn't run gh: {error}"))?;
    let mut command = crate::platform::command(gh);
    command
        .args(args)
        .current_dir(neutral.path())
        .envs(git::hardened_env(repo))
        .env("GIT_CEILING_DIRECTORIES", neutral.path().parent().unwrap_or(neutral.path()))
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::own_group(&mut command);
    let mut child = command.spawn().map_err(|error| format!("Couldn't run gh: {error}"))?;
    let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(out) = out.as_mut() {
            let _ = out.read_to_string(&mut text);
        }
        text
    });
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(err) = err.as_mut() {
            let _ = err.take(8_192).read_to_string(&mut text);
        }
        text
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() > GH_TIMEOUT => {
                crate::platform::kill_group(child.id());
                let _ = child.wait();
                return Err(format!("gh took longer than {}s. Try again.", GH_TIMEOUT.as_secs()));
            },
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => return Err(error.to_string()),
        }
    };
    let text = reader.join().unwrap_or_default();
    let errors = errors.join().unwrap_or_default();
    if status.success() {
        return Ok(text);
    }
    let why = errors.lines().chain(text.lines()).map(str::trim).find(|line| !line.is_empty()).unwrap_or("no reason given");
    Err(format!("gh {}: {why}", args.first().copied().unwrap_or_default()))
}

/// The `gh` to use, signed in on github.com: [`SET_UP`] otherwise.
pub fn ready() -> Result<PathBuf, String> {
    let gh = gh().ok_or(SET_UP)?;
    run_gh(&gh, None, &["auth", "status", "--hostname", "github.com", "--active"]).map_err(|_| SET_UP.to_string())?;
    Ok(gh)
}

/// Opens the task's pull request: pushes its branch to `origin`, then `gh pr create` against its
/// base with its title and description. Refuses while its folder has uncommitted changes (they
/// wouldn't be in it), and when it has one already.
pub fn open(project: &Project, task: &Task) -> Result<(Task, Pr), String> {
    // As its file has it now (a task built from a board row knows no file to write).
    let task = &task::get(project, &[], &task.key)?;
    if project.kind != ProjectKind::Code {
        return Err("Pull requests are for code projects.".into());
    }
    if let Some(n) = task.pr {
        return Err(format!("Task {} has pull request #{n} already.", task.key));
    }
    let (repo, base, branch) = task::git_parts(project, task)?;
    let slug = repo_slug(&repo)?;
    // Pushed from the task's own folder, with its branch checked out ([`git::push_branch`]).
    if !task.started() {
        return Err("Start the task first: a pull request needs its branch's commits.".into());
    }
    let dir = task.dir.clone();
    git::check_plain_branch(&repo, &branch)?;
    git::check_plain_branch(&repo, task::merge_target(&base))?;
    let dirty = git::dirty_files(&task.dir)?;
    if !dirty.is_empty() {
        let files = if dirty.len() == 1 { "1 file".to_string() } else { format!("{} files", dirty.len()) };
        return Err(format!("Commit the task's changes first ({files} not committed): a pull request has only commits."));
    }
    let gh = ready()?;
    let pushed = git::push_branch(&dir, &branch);
    crate::approval::blocks::note_git(project, &repo, "push", &pushed, task.id.as_deref().or(Some(task.key.as_str())));
    pushed?;
    let body = if task.body.trim().is_empty() { task.id.clone().map(|id| format!("Task {id}")).unwrap_or_default() } else { task.body.clone() };
    // A task from origin/main asks to land on main.
    let base = task::merge_target(&base);
    // Each value joined to its flag, so none (a title starting with "-") reads as an option.
    let args = [
        format!("--repo={slug}"),
        format!("--head={branch}"),
        format!("--base={base}"),
        format!("--title={}", task.title),
        format!("--body={body}"),
    ];
    let mut create = vec!["pr", "create"];
    create.extend(args.iter().map(String::as_str));
    let made = run_gh(&gh, Some(&repo), &create)?;
    let number = number_in(&made).ok_or_else(|| format!("gh made a pull request but didn't say which: {}", made.trim()))?;
    let task = task::set_pr(project, task, number)?;
    let pr = view_number(&gh, &repo, &slug, number)?;
    Ok((task, pr))
}

/// The number at the end of a pull request URL in `text` (…/pull/12).
fn number_in(text: &str) -> Option<u32> {
    text.lines().rev().find_map(|line| line.trim().rsplit_once("/pull/")?.1.trim_end_matches('/').parse().ok())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewJson {
    number: u32,
    #[serde(default)]
    url: String,
    state: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    merge_commit: Option<Oid>,
    #[serde(default)]
    status_check_rollup: Vec<Check>,
}

#[derive(Deserialize)]
struct Oid {
    oid: String,
}

/// A check run (status, conclusion) or a commit status (state).
#[derive(Deserialize)]
struct Check {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    state: Option<String>,
}

const FIELDS: &str = "number,url,state,isDraft,mergeCommit,statusCheckRollup";

fn parse_view(text: &str) -> Result<Pr, String> {
    let view: ViewJson = serde_json::from_str(text).map_err(|error| format!("gh pr view said something unexpected: {error}"))?;
    let state = match view.state.as_str() {
        "MERGED" => State::Merged,
        "CLOSED" => State::Closed,
        _ if view.is_draft => State::Draft,
        _ => State::Open,
    };
    let mut checks = Checks::default();
    for check in &view.status_check_rollup {
        let word = check.conclusion.as_deref().filter(|word| !word.is_empty()).or(check.state.as_deref()).unwrap_or("");
        let done = check.status.as_deref().is_none_or(|status| status == "COMPLETED");
        match word {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" if done => checks.passed += 1,
            "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE" if done => checks.failed += 1,
            _ => checks.pending += 1,
        }
    }
    Ok(Pr { number: view.number, url: view.url, state, checks, merge_commit: view.merge_commit.map(|oid| oid.oid) })
}

fn view_number(gh: &Path, repo: &Path, slug: &str, number: u32) -> Result<Pr, String> {
    let repo_arg = format!("--repo={slug}");
    parse_view(&run_gh(gh, Some(repo), &["pr", "view", &number.to_string(), &repo_arg, "--json", FIELDS])?)
}

/// The task's pull request as GitHub has it now; None when it has none.
pub fn view(project: &Project, task: &Task) -> Result<Option<Pr>, String> {
    let Some(number) = task.pr else { return Ok(None) };
    let repo = project.repo().ok_or_else(|| format!("{} has no repository.", project.name))?;
    let slug = repo_slug(&repo)?;
    let gh = gh().ok_or(SET_UP)?;
    view_number(&gh, &repo, &slug, number).map(Some)
}

/// [`view`], and the task marked Done (with GitHub's merge commit) once its pull request merged.
pub fn sync(project: &Project, task: &Task) -> Result<(Task, Option<Pr>), String> {
    let task = &task::get(project, &[], &task.key)?;
    let Some(pr) = view(project, task)? else { return Ok((task.clone(), None)) };
    let task = if pr.state == State::Merged && task.status != TaskStatus::Done {
        task::merged_on_github(project, task, pr.merge_commit.as_deref())?
    } else {
        task.clone()
    };
    Ok((task, Some(pr)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_reads_state_and_checks() {
        let text = r#"{"number":12,"url":"https://github.com/o/r/pull/12","state":"OPEN","isDraft":false,"mergeCommit":null,
            "statusCheckRollup":[{"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"},
            {"__typename":"CheckRun","status":"IN_PROGRESS","conclusion":""},
            {"__typename":"CheckRun","status":"COMPLETED","conclusion":"FAILURE"},
            {"__typename":"StatusContext","state":"SUCCESS"},{"__typename":"StatusContext","state":"PENDING"}]}"#;
        let pr = parse_view(text).unwrap();
        assert_eq!((pr.number, pr.state), (12, State::Open));
        assert_eq!(pr.checks, Checks { passed: 2, failed: 1, pending: 2 });
        assert_eq!(pr.summary(), "PR #12 · open · 1 of 5 checks failed");
        assert_eq!(pr.short(), "PR #12 · 1 failed");
        let merged = parse_view(r#"{"number":3,"url":"u","state":"MERGED","isDraft":false,"mergeCommit":{"oid":"abc"},"statusCheckRollup":[]}"#).unwrap();
        assert_eq!((merged.state, merged.merge_commit.as_deref()), (State::Merged, Some("abc")));
        assert_eq!((merged.summary().as_str(), merged.short().as_str()), ("PR #3 · merged", "PR #3 · merged"));
        let draft = parse_view(r#"{"number":4,"state":"OPEN","isDraft":true}"#).unwrap();
        assert_eq!(draft.summary(), "PR #4 · draft");
        assert_eq!(Checks { passed: 3, failed: 0, pending: 0 }.words().as_deref(), Some("checks 3/3 passed"));
        assert_eq!(Checks { passed: 1, failed: 0, pending: 2 }.words().as_deref(), Some("checks running, 1/3 passed"));
    }

    #[test]
    fn only_a_plain_github_com_origin_names_a_repository() {
        for (url, slug) in [
            ("https://github.com/kitsune/booking.git", Some("kitsune/booking")),
            ("https://github.com/kitsune/booking", Some("kitsune/booking")),
            ("git@github.com:kitsune/booking.git", Some("kitsune/booking")),
            ("ssh://git@github.com/kitsune/my.site/", Some("kitsune/my.site")),
            ("https://gitlab.com/kitsune/booking.git", None),
            ("https://github.com.evil.com/kitsune/booking", None),
            ("https://token@github.com/kitsune/booking", None),
            ("https://github.com/kitsune/booking/extra", None),
            ("https://github.com/-x/booking", None),
            ("https://github.com/kitsune/..", None),
            ("https://github.com/kit sune/booking", None),
            ("/tmp/origin.git", None),
        ] {
            assert_eq!(github_repo(url).as_deref(), slug, "{url}");
        }
    }

    #[test]
    fn the_number_is_read_off_the_url_gh_prints() {
        assert_eq!(number_in("Creating pull request…\nhttps://github.com/o/r/pull/42\n"), Some(42));
        assert_eq!(number_in("nothing"), None);
    }

    /// A stand-in `gh` that answers from files next to it: signed in unless `signed-out` is
    /// there, a new pull request #7, and `view.json` for `pr view`. Each call is logged.
    #[cfg(unix)]
    fn stub_gh(dir: &Path) -> PathBuf {
        let gh = dir.join("gh");
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> {d}/calls
{{ echo "cwd $(pwd -P)"; echo "nosystem $GIT_CONFIG_NOSYSTEM count $GIT_CONFIG_COUNT"; env | grep '^GIT_CONFIG_KEY_' | sed 's/.*=/key /'; }} >> {d}/env
case "$1 $2" in
  "auth status") [ -e {d}/signed-out ] && {{ echo "You are not logged into any GitHub hosts." >&2; exit 1; }}; exit 0;;
  "pr create") echo "https://github.com/kitsune/booking/pull/7";;
  "pr view") cat {d}/view.json;;
  *) echo "unknown $@" >&2; exit 2;;
esac
"#,
            d = dir.display()
        );
        std::fs::write(&gh, script).unwrap();
        crate::platform::set_mode(&gh, 0o755).unwrap();
        gh
    }

    #[cfg(unix)]
    #[test]
    fn a_task_opens_its_pull_request_and_is_done_when_it_merges() {
        let (_dir, project) = crate::task::tests::setup();
        let stub = tempfile::tempdir().unwrap();
        let gh = stub_gh(stub.path());
        // SAFETY: only these tests read LOOMFOX_GH, and only this one sets it.
        unsafe { std::env::set_var("LOOMFOX_GH", &gh) };
        let repo = project.path.join("repo");
        let origin = stub.path().join("origin.git");
        git::tests::run(stub.path(), &["init", "-q", "--bare", origin.to_str().unwrap()]);
        let task = task::create(&project, &task::NewTask { title: "Add terms page".into(), ..Default::default() }).unwrap();
        let task = task::start(&project, &task).unwrap();

        // No origin: nothing is pushed or asked of gh. Not on github.com: the same.
        assert_eq!(open(&project, &task).unwrap_err(), "This repository has no origin remote to push to.");
        git::tests::run(&repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
        assert_eq!(open(&project, &task).unwrap_err(), NOT_GITHUB);
        // On GitHub as far as gh knows; pushed to the bare repository here.
        git::tests::run(&repo, &["remote", "set-url", "origin", "https://github.com/kitsune/booking.git"]);
        git::tests::run(&repo, &["config", "remote.origin.pushurl", origin.to_str().unwrap()]);
        // The repository isn't trusted (one Loomfox made is, so take that back): its own
        // pre-push hook never runs.
        git::untrust(&repo).unwrap();
        assert!(!git::trusted(&repo));
        let ran = stub.path().join("hook-ran");
        let hook = repo.join(".git/hooks/pre-push");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", ran.display())).unwrap();
        crate::platform::set_mode(&hook, 0o755).unwrap();
        // Uncommitted work isn't in a pull request.
        std::fs::write(task.dir.join("terms.md"), "# Terms\n").unwrap();
        assert!(open(&project, &task).unwrap_err().starts_with("Commit the task's changes first (1 file"));
        git::tests::run(&task.dir, &["add", "-A"]);
        git::tests::run(&task.dir, &["commit", "-qm", "Terms"]);
        // Signed out: how to set gh up, and nothing pushed.
        std::fs::write(stub.path().join("signed-out"), "").unwrap();
        assert_eq!(open(&project, &task).unwrap_err(), SET_UP);
        assert!(git::tests::run(&origin, &["branch", "--list"]).trim().is_empty());
        std::fs::remove_file(stub.path().join("signed-out")).unwrap();

        std::fs::write(
            stub.path().join("view.json"),
            r#"{"number":7,"url":"https://github.com/kitsune/booking/pull/7","state":"OPEN","isDraft":false,"statusCheckRollup":[{"status":"IN_PROGRESS"}]}"#,
        )
        .unwrap();
        // Not trusted: git may reach a remote only over https or ssh, so not this folder.
        assert!(open(&project, &task).unwrap_err().contains("transport 'file' not allowed"));
        git::TEST_FILE_REMOTES.with(|allow| allow.set(true));
        let (task, pr) = open(&project, &task).unwrap();
        assert_eq!((task.pr, pr.number, pr.state), (Some(7), 7, State::Open));
        assert_eq!(pr.summary(), "PR #7 · open · checks running, 0/1 passed");
        // The branch is on origin, and gh was asked for exactly this pull request.
        assert!(git::tests::run(&origin, &["branch", "--list"]).contains("task/1-add-terms-page"));
        assert!(!ran.exists(), "the repository's pre-push hook ran");
        let calls = std::fs::read_to_string(stub.path().join("calls")).unwrap();
        assert!(calls.contains("auth status --hostname github.com --active"), "{calls}");
        assert!(
            calls.contains("pr create --repo=kitsune/booking --head=task/1-add-terms-page --base=main --title=Add terms page --body="),
            "{calls}"
        );
        assert!(calls.contains("pr view 7 --repo=kitsune/booking --json"), "{calls}");
        // gh ran outside the repository, with git's hardened config in its environment.
        let env = std::fs::read_to_string(stub.path().join("env")).unwrap();
        let repo_real = repo.canonicalize().unwrap();
        for line in env.lines().filter(|line| line.starts_with("cwd ")) {
            let cwd = std::path::PathBuf::from(&line[4..]);
            assert!(!cwd.starts_with(&repo_real) && !cwd.starts_with(project.path.canonicalize().unwrap()), "{line}");
            assert!(cwd.file_name().unwrap().to_string_lossy().starts_with("loomfox-gh"), "{line}");
        }
        assert!(env.lines().all(|line| !line.starts_with("nosystem") || line.starts_with("nosystem 1 count ")), "{env}");
        for key in ["core.hooksPath", "core.fsmonitor", "core.sshCommand", "credential.helper", "core.attributesFile"] {
            assert!(env.contains(&format!("key {key}")), "{key} not overridden for gh: {env}");
        }
        // Read back from the task file; a second one is refused.
        let task = task::get(&project, &[], &task.key).unwrap();
        assert_eq!(task.pr, Some(7));
        assert!(open(&project, &task).unwrap_err().contains("#7 already"));

        // Still open: nothing changes. Merged on GitHub: Done, with its merge commit; the folder stays.
        assert_eq!(sync(&project, &task).unwrap().0.status, TaskStatus::Doing);
        std::fs::write(
            stub.path().join("view.json"),
            r#"{"number":7,"url":"u","state":"MERGED","isDraft":false,"mergeCommit":{"oid":"abc123"},"statusCheckRollup":[]}"#,
        )
        .unwrap();
        // A task as a board row builds it (no file): still the same task file, never a new one.
        let from_row = Task { file: None, ..task.clone() };
        let (done, pr) = sync(&project, &from_row).unwrap();
        assert_eq!(task::list(&project, &[], &|id| id.to_string()).len(), 1);
        assert_eq!(pr.unwrap().state, State::Merged);
        assert_eq!((done.status, done.merged_commit.as_deref()), (TaskStatus::Done, Some("abc123")));
        assert!(done.dir.is_dir());
        unsafe { std::env::remove_var("LOOMFOX_GH") };
    }
}
