//! Restore a task's worktree to a commit its bot made, and take it back.
//!
//! Restore never loses anything: work not committed is stashed (named with the time), the
//! commit it stood at gets a branch `loomfox/before-restore-<yyyymmdd-hhmmss>`, and only then
//! is the worktree reset to the commit. [`undo`] saves what happened since the same way, then
//! resets to that branch and puts the stash back.

use std::path::Path;

/// What a restore set aside, for [`undo`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// The commit restored to, short.
    pub sha: String,
    /// The branch at the commit the worktree stood at before.
    pub branch: String,
    /// The stash commit holding the work that wasn't committed, if there was any.
    pub stash: Option<String>,
}

impl Saved {
    /// `<sha> <branch> <stash or ->`: how an activity line keeps it.
    pub fn detail(&self) -> String {
        format!("{} {} {}", self.sha, self.branch, self.stash.as_deref().unwrap_or("-"))
    }

    /// The other way from [`Saved::detail`].
    pub fn parse(detail: &str) -> Option<Self> {
        let mut words = detail.split_whitespace();
        let (sha, branch, stash) = (words.next()?, words.next()?, words.next()?);
        Some(Self { sha: sha.to_string(), branch: branch.to_string(), stash: (stash != "-").then(|| stash.to_string()) })
    }
}

/// The branch name a restore at `stamp` (`yyyymmdd-hhmmss`) keeps the old state on.
pub fn branch_for(stamp: &str) -> String {
    format!("loomfox/before-restore-{stamp}")
}

/// The commit a `git commit` printed: `[main a3f9c21] Add the failing test` (also
/// `[main (root-commit) a3f9c21] …`) gives ("a3f9c21", "Add the failing test").
pub fn committed(output: &str) -> Option<(String, String)> {
    output.lines().find_map(|line| {
        let rest = line.trim().strip_prefix('[')?;
        let (inside, subject) = rest.split_once("] ")?;
        let sha = inside.split_whitespace().last()?;
        (sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit())).then(|| (sha.to_string(), subject.trim().to_string()))
    })
}

/// Resets `worktree` to `sha` after saving where it was (see the module). `live`: the bot whose
/// run works in this worktree now; then nothing changes and the error says why.
pub fn restore(worktree: &Path, sha: &str, stamp: &str, live: Option<&str>) -> Result<Saved, String> {
    if let Some(name) = live {
        return Err(format!("{name} is working in this folder now. Stop the run first, then restore."));
    }
    let target = git(worktree, &["rev-parse", "--verify", "--quiet", &format!("{sha}^{{commit}}")]).map_err(|_| format!("{sha} isn't a commit in this folder."))?;
    let head = git(worktree, &["rev-parse", "HEAD"])?;
    let branch = branch_for(stamp);
    let dirty = !git(worktree, &["status", "--porcelain", "--untracked-files=all"])?.trim().is_empty();
    let stash = if dirty {
        let short = &target.trim()[..7.min(target.trim().len())];
        git(worktree, &["stash", "push", "--include-untracked", "--message", &format!("Loomfox: before restoring to {short} at {stamp}")])?;
        Some(git(worktree, &["rev-parse", "stash@{0}"])?.trim().to_string())
    } else {
        None
    };
    if let Err(error) = git(worktree, &["branch", &branch, head.trim()]) {
        // Put the work back as it was before saying no.
        if stash.is_some() {
            let _ = git(worktree, &["stash", "pop", "--index"]);
        }
        return Err(error);
    }
    git(worktree, &["reset", "--hard", target.trim()])?;
    Ok(Saved { sha: sha.to_string(), branch, stash })
}

/// Takes a restore back: `worktree` to `saved.branch` again, the stashed work put back (and its
/// stash entry dropped). What happened in the folder since the restore is saved first, as
/// restore saves: work not committed in a stash, and new commits on
/// `loomfox/before-undo-<stamp>`. `live` refuses as [`restore`] does.
pub fn undo(worktree: &Path, saved: &Saved, stamp: &str, live: Option<&str>) -> Result<(), String> {
    if let Some(name) = live {
        return Err(format!("{name} is working in this folder now. Stop the run first, then undo."));
    }
    let to = git(worktree, &["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", saved.branch)])
        .map_err(|_| format!("The saved branch {} is gone, so there is nothing to go back to.", saved.branch))?;
    let restored = git(worktree, &["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", saved.sha)]).unwrap_or_default();
    let head = git(worktree, &["rev-parse", "HEAD"])?;
    if head.trim() != restored.trim() {
        git(worktree, &["branch", &undo_branch_for(stamp), head.trim()])?;
    }
    if !git(worktree, &["status", "--porcelain", "--untracked-files=all"])?.trim().is_empty() {
        git(worktree, &["stash", "push", "--include-untracked", "--message", &format!("Loomfox: before undoing the restore to {} at {stamp}", saved.sha)])?;
    }
    git(worktree, &["reset", "--hard", to.trim()])?;
    if let Some(stash) = &saved.stash {
        git(worktree, &["stash", "apply", "--index", stash])?;
        let list = git(worktree, &["stash", "list", "--format=%H"]).unwrap_or_default();
        if let Some(at) = list.lines().position(|line| line.trim() == stash) {
            let _ = git(worktree, &["stash", "drop", &format!("stash@{{{at}}}")]);
        }
    }
    Ok(())
}

/// The branch an undo at `stamp` keeps commits made after the restore on.
pub fn undo_branch_for(stamp: &str) -> String {
    format!("loomfox/before-undo-{stamp}")
}

/// git in `dir` with the repository's hooks off: stdout, or stderr as the error.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = crate::git::command(Some(dir), args, crate::git::Hooks::Off)?.output().map_err(|error| format!("could not run git: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() { format!("git {} failed", args.join(" ")) } else { stderr })
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn run(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A repo with two commits: "one" then "two" (its file reads 1 then 2). Returns the first's sha.
    fn repo() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        run(repo, &["init", "-q", "-b", "main"]);
        run(repo, &["config", "user.name", "t"]);
        run(repo, &["config", "user.email", "t@example.com"]);
        run(repo, &["config", "commit.gpgsign", "false"]);
        // Windows runners set core.autocrlf=true, which would check "1\n" out as "1\r\n".
        run(repo, &["config", "core.autocrlf", "false"]);
        std::fs::write(repo.join("f.txt"), "1\n").unwrap();
        run(repo, &["add", "."]);
        run(repo, &["commit", "-q", "-m", "one"]);
        let first = run(repo, &["rev-parse", "--short", "HEAD"]);
        std::fs::write(repo.join("f.txt"), "2\n").unwrap();
        run(repo, &["commit", "-q", "-am", "two"]);
        (dir, first)
    }

    #[test]
    fn a_commit_line_gives_its_sha_and_subject() {
        assert_eq!(committed("[main a3f9c21] Add the failing test\n 1 file changed"), Some(("a3f9c21".into(), "Add the failing test".into())));
        assert_eq!(committed("[fix/7814 (root-commit) 0d1e2f3] First"), Some(("0d1e2f3".into(), "First".into())));
        assert_eq!(committed("nothing to commit, working tree clean"), None);
        let saved = Saved { sha: "a3f9c21".into(), branch: branch_for("20261213-061000"), stash: None };
        assert_eq!(Saved::parse(&saved.detail()), Some(saved));
    }

    #[test]
    fn restore_resets_and_undo_brings_it_all_back() {
        let (dir, first) = repo();
        let repo = dir.path();
        let before = run(repo, &["rev-parse", "HEAD"]);
        let saved = restore(repo, &first, "20261213-061000", None).unwrap();
        assert_eq!(std::fs::read_to_string(repo.join("f.txt")).unwrap(), "1\n");
        assert_eq!(saved.stash, None);
        assert_eq!(run(repo, &["rev-parse", &saved.branch]), before, "the old state is kept on its branch");
        undo(repo, &saved, "20261213-070000", None).unwrap();
        assert_eq!(run(repo, &["rev-parse", "HEAD"]), before);
        assert_eq!(std::fs::read_to_string(repo.join("f.txt")).unwrap(), "2\n");
    }

    #[test]
    fn work_not_committed_is_stashed_and_put_back() {
        let (dir, first) = repo();
        let repo = dir.path();
        std::fs::write(repo.join("f.txt"), "2 and more\n").unwrap();
        std::fs::write(repo.join("new.txt"), "fresh\n").unwrap();
        let saved = restore(repo, &first, "20261213-061500", None).unwrap();
        assert!(saved.stash.is_some());
        assert!(run(repo, &["stash", "list"]).contains("Loomfox: before restoring to"));
        assert_eq!(std::fs::read_to_string(repo.join("f.txt")).unwrap(), "1\n");
        assert!(!repo.join("new.txt").exists());
        undo(repo, &saved, "20261213-070000", None).unwrap();
        assert_eq!(std::fs::read_to_string(repo.join("f.txt")).unwrap(), "2 and more\n");
        assert_eq!(std::fs::read_to_string(repo.join("new.txt")).unwrap(), "fresh\n");
        assert_eq!(run(repo, &["stash", "list"]), "", "its stash entry is dropped once back");
    }

    #[test]
    fn undo_keeps_what_happened_after_the_restore() {
        let (dir, first) = repo();
        let repo = dir.path();
        let before = run(repo, &["rev-parse", "HEAD"]);
        let saved = restore(repo, &first, "20261213-061000", None).unwrap();
        // After the restore: a new commit, then work not committed.
        std::fs::write(repo.join("later.txt"), "later\n").unwrap();
        run(repo, &["add", "later.txt"]);
        run(repo, &["commit", "-q", "-m", "later"]);
        let later = run(repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("f.txt"), "1 and an edit\n").unwrap();
        undo(repo, &saved, "20261213-070000", None).unwrap();
        assert_eq!(run(repo, &["rev-parse", "HEAD"]), before);
        assert_eq!(run(repo, &["rev-parse", &undo_branch_for("20261213-070000")]), later, "the new commit is kept on its branch");
        let stashed = run(repo, &["stash", "list"]);
        assert!(stashed.contains("Loomfox: before undoing the restore to"), "{stashed}");
        assert!(run(repo, &["stash", "show", "-p", "stash@{0}"]).contains("+1 and an edit"), "the edit is kept in the stash");
    }

    #[test]
    fn nothing_changes_while_a_run_works_there() {
        let (dir, first) = repo();
        let repo = dir.path();
        let before = run(repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("f.txt"), "mid-edit\n").unwrap();
        let error = restore(repo, &first, "20261213-062000", Some("Theo")).unwrap_err();
        assert_eq!(error, "Theo is working in this folder now. Stop the run first, then restore.");
        assert_eq!(run(repo, &["rev-parse", "HEAD"]), before);
        assert_eq!(std::fs::read_to_string(repo.join("f.txt")).unwrap(), "mid-edit\n");
        assert_eq!(run(repo, &["stash", "list"]), "");
        assert_eq!(run(repo, &["branch", "--list", "loomfox/*"]), "");
        let saved = Saved { sha: first.clone(), branch: branch_for("20261213-061000"), stash: None };
        assert_eq!(undo(repo, &saved, "20261213-062000", Some("Theo")).unwrap_err(), "Theo is working in this folder now. Stop the run first, then undo.");
    }
}
