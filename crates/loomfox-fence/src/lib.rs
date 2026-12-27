//! Prototype of the fence the session host puts around every agent session it starts.
//!
//! A bot keeps working as you: project folders, git, sign-ins and the network stay open. The
//! fence closes only:
//! - Loomfox's own folders (the Loomfox folder with its records, the app's state folder, the
//!   session host's folder), for reading and writing, except the worktrees the session works in
//!   and the bot's own notes folder. What a bot posts, mails or asks goes to the host over its
//!   socket, and only the host writes records.
//! - Writing anywhere but the folders the session works in, its own temp folder and notes,
//!   and what the agents write as they run (sign-in tokens, history, sessions).
//! - Handing work to programs outside the fence.
//!
//! macOS only: a Seatbelt profile, applied by running the agent under `/usr/bin/sandbox-exec`
//! ([`Plan::wrap`]). Every process the agent starts inherits it and can't leave it. Paths go in
//! as `-D` parameters, never spliced into the profile's text.

use std::path::{Component, Path, PathBuf};

/// The program that applies a profile and runs a command under it.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// What one session's fence closes and leaves open. Every path is made real
/// ([`real`]) when the profile is built: Seatbelt matches the resolved path.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// The home folder the agent runs with (`HOME`): agent settings are found under it.
    pub home: PathBuf,
    /// The Loomfox folder (`LOOMFOX_ROOT`): globes, companies, projects and their records.
    pub root: PathBuf,
    /// The app's state folder (`LOOMFOX_STATE_DIR`).
    pub state: PathBuf,
    /// The session host's folder (`LOOMFOX_HOST_DIR`), often the state folder itself.
    pub host: PathBuf,
    /// Folders the session works in, read and write: its worktree or the project's own repo.
    pub open: Vec<PathBuf>,
    /// Git folders those worktrees share (a linked worktree's main `.git`), read and write but
    /// their config, attributes and hooks, which the host keeps.
    pub git_dirs: Vec<PathBuf>,
    /// Read-only (and runnable) things the agent's launch needs from closed folders: the shims,
    /// the session's skills plugin and the skill folders it links to, its MCP config.
    pub read_only: Vec<PathBuf>,
    /// The bot's own notes, shared by its Claude Code and Codex sessions.
    pub bot_folder: Option<PathBuf>,
    /// Unix sockets the session may connect to by name (the host's, the app's browser and
    /// simulator sockets, the session's `SSH_AUTH_SOCK`). DNS and the launchd SSH agent are
    /// always allowed.
    pub sockets: Vec<PathBuf>,
    /// The session's own temp folder (its `TMPDIR`, made fresh for it by [`session_tmp`]).
    pub tmp: Option<PathBuf>,
    /// Whether `~/.claude.json` stays writable for the session.
    pub claude_json_writable: bool,
}

/// What Claude Code and Codex write as they run, under `home`: folders, then single files
/// (with the temp files beside them they are written through). Everything else under
/// `~/.claude` and `~/.codex` stays as it is, including what later sessions run or source
/// (shell snapshots, session environments, downloads).
pub fn agent_writable(home: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let claude = home.join(".claude");
    let codex = home.join(".codex");
    let mut folders: Vec<PathBuf> = [
        "projects", "todos", "statsig", "sessions", "ide", "plans", "debug", "file-history", "paste-cache", "telemetry", "cache", "backups", "tasks", "teams", "jobs",
        "feedback", "child-logs",
    ]
    .iter()
    .map(|name| claude.join(name))
    .collect();
    folders.extend(["sessions", "archived_sessions", "log", "cache", "tmp"].iter().map(|name| codex.join(name)));
    // The lock each running Claude Code version holds, so an update elsewhere keeps it.
    folders.push(home.join(".local/state/claude/locks"));
    let mut files: Vec<PathBuf> =
        ["history.jsonl", "stats-cache.json", ".session-stats.json", "mcp-needs-auth-cache.json", ".last-update-result.json", ".last-cleanup"].iter().map(|name| claude.join(name)).collect();
    files.extend(["auth.json", "history.jsonl", "version.json", "models_cache.json"].iter().map(|name| codex.join(name)));
    (folders, files)
}

/// Agent settings and the files your shell, git and programs start from, under `home`: never
/// written by a session, whatever folder they turn out to be in.
pub fn protected(home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = ["settings.json", "settings.local.json", "hooks", "plugins", "agents", "commands", "skills", "output-styles", "CLAUDE.md", "shell-snapshots", "session-env", "downloads"]
        .iter()
        .map(|name| home.join(".claude").join(name))
        .collect();
    out.extend(["config.toml", "rules", "hooks.json", "AGENTS.md", "prompts", "skills", "shell_snapshots"].iter().map(|name| home.join(".codex").join(name)));
    out.extend(
        [
            ".zshrc", ".zshenv", ".zprofile", ".zlogin", ".zlogout", ".bashrc", ".bash_profile", ".bash_login", ".bash_logout", ".profile", ".inputrc", ".config/fish",
            ".gitconfig", ".config/git", ".ssh/config", ".ssh/rc", ".local/bin", "bin", ".cargo/bin", "go/bin", ".bun/bin", ".deno/bin", ".npm-global/bin",
            "Library/LaunchAgents",
        ]
        .iter()
        .map(|name| home.join(name)),
    );
    out
}

/// How far [`shielded`] looks: folders deep, entries in all, links in one chain.
const WALK_DEPTH: usize = 32;
const WALK_ENTRIES: usize = 500_000;
const LINK_HOPS: usize = 32;

/// [`protected`], with every link in it or in its folders followed: each link on the way
/// and what the last one points to (a hook that is a link into a project), and the folders
/// links lead to looked through the same way. An error when that can't be done in full.
pub fn shielded(home: &Path) -> Result<Vec<PathBuf>, String> {
    look(home).map(|(kept, _)| kept)
}

/// [`shielded`], and the folders the links' paths pass through on the way (a `..` in a
/// target leaves a folder), which stay where they are.
fn look(home: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let mut out = Vec::new();
    let mut passed = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut budget = WALK_ENTRIES;
    for path in protected(home) {
        out.push(path.clone());
        let end = follow(&path, &mut out, &mut passed)?;
        single_name(&end)?;
        if end.is_dir() {
            walk(&end, WALK_DEPTH, &mut seen, &mut budget, &mut out, &mut passed)?;
        }
    }
    // A folder's protection covers what is in it.
    out.sort();
    let mut kept: Vec<PathBuf> = Vec::new();
    for path in out {
        if !kept.last().is_some_and(|folder| path.starts_with(folder)) {
            kept.push(path);
        }
    }
    passed.sort();
    passed.dedup();
    Ok((kept, passed))
}

/// `path` with its folder made real.
fn in_real_folder(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real(parent).join(name),
        _ => real(path),
    }
}

/// Follow `path` one part at a time, as the kernel does: every link met on the way, in
/// the middle of the path or at its end, is noted (as itself, in its real folder) and its
/// target spliced in. Returns where the path ends, noted too, even when nothing is there yet.
/// A file kept by name is only kept if that is its only name: a hard link made before the
/// session is another way in.
fn single_name(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.nlink() > 1 => Err(format!("{} has other names (hard links)", path.display())),
        _ => Ok(()),
    }
}

fn follow(path: &Path, out: &mut Vec<PathBuf>, passed: &mut Vec<PathBuf>) -> Result<PathBuf, String> {
    use std::ffi::OsString;
    let parts = |path: &Path| -> Vec<OsString> {
        path.components()
            .filter_map(|part| match part {
                Component::Normal(name) => Some(name.to_os_string()),
                Component::ParentDir => Some(OsString::from("..")),
                _ => None,
            })
            .rev()
            .collect()
    };
    let start = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    let mut todo = parts(&start);
    let mut at = PathBuf::from("/");
    let mut hops = 0;
    while let Some(part) = todo.pop() {
        if part == ".." {
            // Going up leaves a folder that must be there, so nothing can be put in its place.
            if !std::fs::symlink_metadata(&at).is_ok_and(|meta| meta.is_dir()) {
                return Err(format!("{} goes up through {}, which isn't a folder", path.display(), at.display()));
            }
            passed.push(at.clone());
            at.pop();
            continue;
        }
        let next = at.join(&part);
        if !std::fs::symlink_metadata(&next).is_ok_and(|meta| meta.file_type().is_symlink()) {
            at = next;
            continue;
        }
        hops += 1;
        if hops > LINK_HOPS {
            return Err(format!("{} links more than {LINK_HOPS} times", path.display()));
        }
        let target = std::fs::read_link(&next).map_err(|error| format!("{} can't be followed: {error}", next.display()))?;
        out.push(next);
        if target.is_absolute() {
            at = PathBuf::from("/");
        }
        todo.extend(parts(&target));
    }
    out.push(at.clone());
    Ok(at)
}

fn walk(dir: &Path, depth: usize, seen: &mut std::collections::HashSet<PathBuf>, budget: &mut usize, out: &mut Vec<PathBuf>, passed: &mut Vec<PathBuf>) -> Result<(), String> {
    if !seen.insert(real(dir)) {
        return Ok(());
    }
    if depth == 0 {
        return Err(format!("{} is more than {WALK_DEPTH} folders deep", dir.display()));
    }
    let entries = std::fs::read_dir(dir).map_err(|error| format!("{} can't be read: {error}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("{} can't be read: {error}", dir.display()))?;
        *budget = budget.checked_sub(1).ok_or_else(|| format!("more than {WALK_ENTRIES} entries under the agent settings"))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| format!("{} can't be read: {error}", path.display()))?;
        if kind.is_symlink() {
            let end = follow(&path, out, passed)?;
            single_name(&end)?;
            if end.is_dir() {
                walk(&end, depth - 1, seen, budget, out, passed)?;
            }
        } else if kind.is_file() {
            single_name(&path)?;
        } else if kind.is_dir() {
            walk(&path, depth - 1, seen, budget, out, passed)?;
        }
    }
    Ok(())
}

/// Agent settings, matched in every folder a session may write; the agents' own entries in
/// the home folder are matched only for what is nested in them.
const AGENT_ANY: &str = r"/\.(claude|codex)(/|$)|/\.mcp\.json$";
const AGENT_NESTED: &str = r"/\.(claude|codex)/.+/(\.(claude|codex)(/|$)|\.mcp\.json$)";

/// What the host keeps in git folders (submodules' and linked worktrees' too), matched in
/// every folder a session may write.
const GIT_KEPT: [&str; 4] = [
    r"/\.git$",
    r"/\.git/(modules/.+/|worktrees/[^/]+/)?(config|config\.worktree|commondir|gitdir|info/attributes)$",
    r"/\.git/(modules/.+/)?hooks(/|$)",
    // Submodules' git folders, at any depth and in linked worktrees: the host updates them.
    r"/\.git/(.+/)?modules(/|$)",
];
/// Folders in a git folder that stay where they are: not moved away, replaced, or made by a
/// move.
const GIT_FOLDERS: [&str; 2] = [r"/\.git/(modules/.+/)?(worktrees|modules|hooks|info)$", r"/\.git/(modules/.+/)?(worktrees|modules)/[^/]+$"];

/// Devices every program writes.
const DEVICES: &str = r"^/dev/(null|zero|tty.*|ptmx|fd/.*|dtracehelper|std(in|out|err))$";

impl Plan {
    /// Whether every folder this plan opens is one it can safely open: a real folder (its own
    /// last part not a link), resolving to its resolved parent plus its own name, and neither
    /// one of Loomfox's own folders nor holding one.
    pub fn check(&self) -> Result<(), String> {
        self.checked().map(|_| ())
    }

    /// [`Plan::check`], returning the protected set it looked through.
    fn checked(&self) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
        let named = [&self.home, &self.root, &self.state, &self.host].into_iter().chain(&self.open).chain(&self.git_dirs).chain(&self.read_only).chain(self.bot_folder.iter()).chain(&self.sockets).chain(self.tmp.iter());
        for path in named {
            if path.to_string_lossy().chars().any(|ch| ch == '"' || ch == '\\' || ch.is_control()) {
                return Err(format!("{path:?} has a quote, backslash or control character"));
            }
        }
        // The agents' own entries are opened as named: none may be a link or lie elsewhere.
        for path in self.agent_entries() {
            if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
                return Err(format!("{} is a link", path.display()));
            }
            if real(&path) != in_real_folder(&path) {
                return Err(format!("{} resolves elsewhere", path.display()));
            }
        }
        // Nor any of the lock and temp files next to the agents' files.
        for file in self.agent_writable().1 {
            let (Some(parent), Some(name)) = (file.parent(), file.file_name()) else { continue };
            let Ok(entries) = std::fs::read_dir(parent) else { continue };
            let name = name.to_string_lossy();
            for entry in entries.flatten() {
                let sibling = entry.file_name().to_string_lossy().into_owned();
                let Some(rest) = sibling.strip_prefix(&*name) else { continue };
                if [".tmp", ".lock", ".bak", ".backup"].iter().any(|kind| rest.starts_with(kind)) && entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
                    return Err(format!("{} is a link", entry.path().display()));
                }
            }
        }
        let (shielded, passed) = look(&self.home)?;
        let closed: Vec<PathBuf> = [&self.root, &self.state, &self.host].iter().filter(|path| !path.as_os_str().is_empty()).map(|path| real(path)).collect();
        for path in self.open.iter().chain(&self.git_dirs).chain(self.bot_folder.iter()).chain(self.tmp.iter()) {
            if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
                return Err(format!("{} is a link", path.display()));
            }
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(format!("{} has no parent", path.display()));
            };
            let resolved = real(path);
            if resolved != real(parent).join(name) {
                return Err(format!("{} resolves elsewhere", path.display()));
            }
        }
        // Nothing the session can write in may hold, or sit inside, what is kept: Loomfox's
        // folders, agent settings with every link and folder their paths go through.
        let roots = self.open.iter().chain(&self.git_dirs).chain(self.bot_folder.iter()).chain(self.tmp.iter()).map(|path| real(path));
        let writable: Vec<PathBuf> = roots.chain(self.agent_entries().iter().map(|path| in_real_folder(path))).collect();
        for path in &writable {
            let resolved = path;
            if let Some(dir) = closed.iter().find(|dir| dir.starts_with(resolved)) {
                return Err(format!("{} holds {}", path.display(), dir.display()));
            }
            // A link is kept as itself (its folder made real), not as where it points.
            if let Some(file) = shielded.iter().map(|file| in_real_folder(file)).find(|file| file.starts_with(resolved)) {
                return Err(format!("{} holds {}", path.display(), file.display()));
            }
            if let Some(file) = shielded.iter().map(|file| in_real_folder(file)).find(|file| resolved.starts_with(file)) {
                return Err(format!("{} is inside {}", path.display(), file.display()));
            }
            if let Some(dir) = passed.iter().find(|dir| dir.starts_with(resolved)) {
                return Err(format!("{} holds {}", path.display(), dir.display()));
            }
        }
        Ok((shielded, passed))
    }

    /// What the agents write as they run: folders and files.
    fn agent_writable(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let (folders, mut files) = agent_writable(&self.home);
        if self.claude_json_writable {
            files.push(self.home.join(".claude.json"));
        }
        (folders, files)
    }

    fn agent_entries(&self) -> Vec<PathBuf> {
        let (folders, files) = self.agent_writable();
        folders.into_iter().chain(files).collect()
    }

    /// The Seatbelt profile and its parameters (`-D` pairs). Reads are open but for Loomfox's
    /// own folders; writes are closed but for the folders the session works in and what the
    /// agents write as they run.
    pub fn profile(&self) -> (String, Vec<(String, String)>) {
        // check() refuses a plan when the links can't be followed in full; the profile alone
        // still closes what is named.
        let (shielded, passed) = look(&self.home).unwrap_or_else(|_| (protected(&self.home), Vec::new()));
        self.profile_with(shielded, passed)
    }

    fn profile_with(&self, shielded: Vec<PathBuf>, passed: Vec<PathBuf>) -> (String, Vec<(String, String)>) {
        let mut params: Vec<(String, String)> = Vec::new();
        let mut param = |path: &Path| -> String {
            let key = format!("P{}", params.len());
            params.push((key.clone(), path.to_string_lossy().into_owned()));
            format!("(param \"{key}\")")
        };
        let paths = |list: &[&PathBuf]| both(&list.iter().map(|path| path.as_path()).collect::<Vec<_>>());
        let mut lines = vec!["(version 1)".to_string(), "(allow default)".to_string(), "(deny file-write*)".to_string()];
        lines.push(format!("(allow file-write* (regex #\"{DEVICES}\"))"));

        // Loomfox's own folders: closed to reading too.
        let closed = paths(&[&self.root, &self.state, &self.host]);
        lines.push(rule("deny file-read*", closed.iter().map(|path| format!("(subpath {})", param(path)))));

        // Where the session writes, and the way down to it (a folder's own entry, not its
        // listing).
        let roots: Vec<&PathBuf> = self.open.iter().chain(&self.git_dirs).chain(self.bot_folder.iter()).chain(self.tmp.iter()).collect();
        let roots = paths(&roots);
        let readable = paths(&self.read_only.iter().collect::<Vec<_>>());
        let mut walk: Vec<PathBuf> = roots.iter().chain(&readable).flat_map(|path| ancestors(path)).collect();
        walk.sort();
        walk.dedup();
        lines.push(rule("allow file-read-metadata", walk.iter().map(|path| format!("(literal {})", param(path)))));
        lines.push(rule("allow file-read* file-write*", roots.iter().map(|path| format!("(subpath {})", param(path)))));
        lines.push(rule("allow file-read* process-exec", readable.iter().map(|path| format!("(subpath {})", param(path)))));

        // What the agents write as they run.
        // As named, in their real folders: never what an entry that is a link points to.
        let (folders, files) = self.agent_writable();
        let folders: Vec<PathBuf> = folders.iter().map(|path| in_real_folder(path)).collect();
        let files: Vec<PathBuf> = files.iter().map(|path| in_real_folder(path)).collect();
        let mut agent: Vec<String> = folders.iter().map(|path| format!("(subpath {})", param(path))).collect();
        let mut named: Vec<String> = Vec::new();
        for path in &files {
            named.push(format!("(literal {})", param(path)));
            // Its lock and temp files, next to it only. check() refuses quotes, backslashes and
            // control characters; a path with one gets no pattern even without check().
            let text = path.to_string_lossy();
            if !text.chars().any(|ch| ch == '"' || ch == '\\' || ch.is_control()) {
                named.push(format!("(regex #\"^{}\\.(tmp|lock|bak|backup)[^/]*$\")", regex_escape(&text)));
            }
        }
        agent.extend(named.iter().cloned());
        lines.push(rule("allow file-write*", agent.iter().cloned()));
        // None of the files, nor their lock and temp files, may be made a link, by `ln -s` or
        // moved into place.
        if !named.is_empty() {
            lines.push(format!("(deny file-write-create (require-all (vnode-type SYMLINK) (require-any {})))", named.join(" ")));
        }

        // Loomfox's own folders stay closed to writing whatever the agents' entries above
        // open, but for the session's own folders in them.
        lines.push(rule("deny file-write*", closed.iter().map(|path| format!("(subpath {})", param(path)))));
        lines.push(rule("allow file-write*", roots.iter().map(|path| format!("(subpath {})", param(path)))));

        // Agent settings and startup files: closed again after every opening above, as named
        // and as resolved, and none of the folders above them moved away.
        let shielded = paths(&shielded.iter().collect::<Vec<_>>());
        lines.push(rule("deny file-write*", shielded.iter().map(|path| format!("(subpath {})", param(path)))));
        let mut above: Vec<PathBuf> = shielded.iter().flat_map(|path| ancestors(path)).chain(passed.iter().flat_map(|dir| std::iter::once(dir.clone()).chain(ancestors(dir)))).collect();
        above.sort();
        above.dedup();
        lines.push(rule("deny file-write-unlink", above.iter().map(|path| format!("(literal {})", param(path)))));
        // A folder on the way that isn't there yet can't be made (as a link elsewhere) either.
        let missing: Vec<&PathBuf> = above.iter().filter(|path| std::fs::symlink_metadata(path).is_err()).collect();
        lines.push(rule("deny file-write-create", missing.iter().map(|path| format!("(literal {})", param(path)))));

        // Agent settings and what the host keeps in git folders, wherever they sit.
        lines.push(format!("(deny file-write* (require-all (regex #\"{AGENT_ANY}\") (require-not (require-any {}))))", if agent.is_empty() { "(literal \"/\")".to_string() } else { agent.join(" ") }));
        lines.push(format!("(deny file-write* (regex #\"{AGENT_NESTED}\"))"));
        lines.push(rule("deny file-write*", GIT_KEPT.iter().map(|regex| format!("(regex #\"{regex}\")"))));
        // The same for each git folder by its own path, whatever it is named (a bare
        // repository's, a separate git folder).
        let git_dirs = paths(&self.git_dirs.iter().collect::<Vec<_>>());
        let mut kept: Vec<String> = Vec::new();
        let mut folders_kept: Vec<String> = GIT_FOLDERS.iter().map(|regex| format!("(regex #\"{regex}\")")).collect();
        for dir in &git_dirs {
            for name in ["config", "config.worktree", "commondir", "gitdir", "info/attributes"] {
                kept.push(format!("(literal {})", param(&dir.join(name))));
            }
            for name in ["hooks", "modules"] {
                kept.push(format!("(subpath {})", param(&dir.join(name))));
            }
            let worktrees = param(&dir.join("worktrees"));
            kept.push(format!("(require-all (subpath {worktrees}) (regex #\"/worktrees/[^/]+/((config|config\\.worktree|commondir|gitdir|info/attributes)$|(modules|hooks)(/|$))\"))"));
            for name in ["worktrees", "modules", "hooks", "info"] {
                folders_kept.push(format!("(literal {})", param(&dir.join(name))));
            }
            folders_kept.push(format!("(require-all (subpath {worktrees}) (regex #\"/worktrees/[^/]+$\"))"));
        }
        lines.push(rule("deny file-write*", kept.into_iter()));
        lines.push(rule("deny file-write-unlink file-write-create", folders_kept.into_iter()));

        // The roots the session writes in, and the agents' own entries, stay where they are.
        let fixed: Vec<String> = roots.iter().chain(&folders).map(|path| format!("(literal {})", param(path))).collect();
        lines.push(rule("deny file-write-unlink file-write-create", fixed.into_iter()));

        // Work stays inside the fence: no opening apps or documents, no Apple Events.
        lines.push("(deny lsopen)".into());
        lines.push("(deny appleevent-send)".into());
        lines.push("(deny mach-lookup (global-name \"com.apple.coreservices.appleevents\"))".into());

        // Unix sockets: only the named ones, DNS and the launchd SSH agent.
        lines.push("(deny network-outbound (remote unix-socket))".into());
        let mut sockets: Vec<String> = paths(&self.sockets.iter().collect::<Vec<_>>()).iter().map(|path| format!("(path-literal {})", param(path))).collect();
        sockets.push("(path-literal \"/private/var/run/mDNSResponder\")".into());
        sockets.push("(path-regex #\"^/private/tmp/com\\.apple\\.launchd\\.[^/]+/Listeners$\")".into());
        for socket in sockets {
            lines.push(format!("(allow network-outbound (remote unix-socket {socket}))"));
        }
        lines.push("(deny file-link (vnode-type SOCKET))".into());

        // Hard links: only made in the session's own folders.
        lines.push("(deny file-link)".into());
        lines.push(rule("allow file-link", roots.iter().map(|path| format!("(subpath {})", param(path)))));
        lines.push("(deny file-link (vnode-type SOCKET))".into());

        (lines.join("\n"), params)
    }

    /// `program args` run inside the fence: the program and arguments to start instead, once
    /// the plan passes [`Plan::check`].
    pub fn wrap(&self, program: &str, args: &[String]) -> Result<(String, Vec<String>), String> {
        let (shielded, passed) = self.checked()?;
        let (profile, params) = self.profile_with(shielded, passed);
        let mut out: Vec<String> = Vec::new();
        for (key, value) in params {
            out.push("-D".into());
            out.push(format!("{key}={value}"));
        }
        out.push("-p".into());
        out.push(profile);
        out.push(program.to_string());
        out.extend(args.iter().cloned());
        Ok((SANDBOX_EXEC.to_string(), out))
    }
}

fn regex_escape(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, ch| {
        if "\\.^$|?*+()[]{}".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
        out
    })
}

/// A line for the agent's instructions: where its temp files go.
pub const AGENT_NOTE: &str = "Use $TMPDIR for temporary files; /tmp is read-only in this session.";

/// What [`session_tools`] puts in the session's temp folder: `mktemp` that, given no folder
/// and no template, makes its file in `$TMPDIR` (macOS's own uses the user temp folder).
const MKTEMP: &str = r#"#!/bin/sh
skip=
for arg in "$@"; do
  if [ -n "$skip" ]; then skip=; continue; fi
  case $arg in
    -p*|-[dqu]*p*|--tmpdir*) exec /usr/bin/mktemp "$@" ;;
    -t|-[dqu]*t) skip=1 ;;
    -*) ;;
    *) exec /usr/bin/mktemp "$@" ;;
  esac
done
exec /usr/bin/mktemp -p "${TMPDIR:-/tmp}" "$@"
"#;

/// The session's own tools, in `bin` under its temp folder `tmp`; the host puts the returned
/// folder first on the session's `PATH`.
pub fn session_tools(tmp: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::io::Write;
    let bin = tmp.join("bin");
    std::fs::DirBuilder::new().mode(0o700).create(&bin)?;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o700).open(bin.join("mktemp"))?;
    file.write_all(MKTEMP.as_bytes())?;
    Ok(bin)
}

/// A fresh temp folder for one session under `parent`, open only to you (0700), made new
/// (never one that was already there).
pub fn session_tmp(parent: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let dir = parent.join(format!("lf-{}-{n}-{stamp:x}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(real(&dir)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

/// A rule over several filters; a rule with none matches nothing and is left out.
fn rule(head: &str, filters: impl Iterator<Item = String>) -> String {
    let filters: Vec<String> = filters.collect();
    if filters.is_empty() { format!(";; ({head}) has nothing to match") } else { format!("({head}\n  {})", filters.join("\n  ")) }
}

/// Each path as given and as resolved, when they differ (`/tmp` is `/private/tmp`; a link's
/// target): Seatbelt matches the resolved one, the given one costs nothing.
fn both(paths: &[&Path]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        let resolved = real(path);
        if resolved != *path {
            out.push(path.to_path_buf());
        }
        out.push(resolved);
    }
    out.sort();
    out.dedup();
    out
}

/// `path` resolved as far as it exists, the rest kept as written (a folder made later).
pub fn real(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path.to_path_buf();
    loop {
        if let Ok(found) = std::fs::canonicalize(&at) {
            return rest.iter().rev().fold(found, |path: PathBuf, part| path.join(part));
        }
        match (at.file_name().map(|name| name.to_os_string()), at.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                at = parent.to_path_buf();
            },
            _ => return path.to_path_buf(),
        }
    }
}

/// Every folder above `path`, not `/` itself.
fn ancestors(path: &Path) -> Vec<PathBuf> {
    path.ancestors().skip(1).filter(|dir| dir.components().any(|part| matches!(part, Component::Normal(_)))).map(Path::to_path_buf).collect()
}

/// Whether the process `pid` runs in a sandbox: a fenced session's program, or anything it
/// started, however it left its parents (double fork, `setsid`). The host can treat a caller
/// on its socket by this, which the kernel keeps for the process's whole life. None where it
/// can't be told.
pub fn is_sandboxed(pid: u32) -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn sandbox_check(pid: libc::pid_t, operation: *const libc::c_char, kind: libc::c_int, ...) -> libc::c_int;
        }
        // SAFETY: with no operation and SANDBOX_FILTER_NONE (0), sandbox_check reads nothing
        // more and answers whether the process is sandboxed (1) or not (0).
        let answer = unsafe { sandbox_check(pid as libc::pid_t, std::ptr::null(), 0) };
        match answer {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_go_in_as_parameters_never_as_text() {
        let plan = Plan { home: "/h".into(), root: "/h/lf \"x\") (allow default".into(), state: "/s".into(), host: "/s".into(), ..Plan::default() };
        let (profile, params) = plan.profile();
        assert!(!profile.contains("(allow default\""));
        assert!(params.iter().any(|(_, value)| value.contains("\"x\")")));
    }

    #[test]
    fn ancestors_stop_above_the_root() {
        assert_eq!(ancestors(Path::new("/a/b/c")), vec![PathBuf::from("/a/b"), PathBuf::from("/a")]);
    }
}
