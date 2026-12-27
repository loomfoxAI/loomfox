//! Prototype of the fence the session host puts around every agent session it starts.
//!
//! A bot keeps working as you: project folders, git, sign-ins and the network stay open. The
//! fence closes only:
//! - Loomfox's own folders (the Loomfox folder with its records, the app's state folder, the
//!   session host's folder), for reading and writing, except the worktrees the session works in
//!   and the bot's own notes folder. What a bot posts, mails or asks goes to the host over its
//!   socket, and only the host writes records.
//! - Agent settings and the files your shell, git and programs start from: read-only.
//!   Sign-in tokens, history and temp files stay writable.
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
    /// The session's own temp folder (its `TMPDIR`, made fresh for it by [`session_tmp`]): read
    /// and write, and the one folder whose sockets it may connect to.
    pub tmp: Option<PathBuf>,
    /// Whether `~/.claude.json` stays writable for the session.
    pub claude_json_writable: bool,
}

/// The agent settings a fenced session may read but not change, under `home`. Folders close
/// with everything in them; sign-in tokens, history, sessions and temp files are not listed.
pub fn agent_settings(home: &Path) -> Vec<PathBuf> {
    let claude = home.join(".claude");
    let codex = home.join(".codex");
    let mut out: Vec<PathBuf> = ["settings.json", "settings.local.json", "hooks", "plugins", "agents", "commands", "skills", "output-styles", "CLAUDE.md"]
        .iter()
        .map(|name| claude.join(name))
        .collect();
    out.extend(["config.toml", "rules", "hooks.json", "AGENTS.md", "prompts", "skills"].iter().map(|name| codex.join(name)));
    out.push(home.join("Library/LaunchAgents"));
    out
}

/// Files and folders the user's own shell, git and programs start from, under `home`, and the
/// folders on a usual `PATH` a user can write: read-only for a fenced session.
pub fn startup_files(home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = [
        ".zshrc", ".zshenv", ".zprofile", ".zlogin", ".zlogout", ".bashrc", ".bash_profile", ".bash_login", ".bash_logout", ".profile", ".inputrc", ".config/fish",
        ".gitconfig", ".config/git", ".ssh/config", ".ssh/rc", ".local/bin", "bin", ".cargo/bin", "go/bin", ".bun/bin", ".deno/bin", ".npm-global/bin",
    ]
    .iter()
    .map(|name| home.join(name))
    .collect();
    out.extend(["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"].iter().map(PathBuf::from));
    out
}

/// Agent settings matched in any folder, whoever's project it is: a folder holding them, made
/// anywhere and moved into a project, would pass every rule about the project. Only the
/// user's own `~/.claude` and `~/.codex` are opened again ([`Plan::profile`]).
const AGENT_FOLDERS: [&str; 3] = [r"/\.claude(/|$)", r"/\.mcp\.json$", r"/\.codex(/|$)"];

/// What the host keeps in a git folder, matched in every folder the session may write.
const GIT_KEPT: [&str; 3] = [r"/\.git$", r"/\.git/(config|config\.worktree|info/attributes|hooks(/.*)?)$", r"/\.git/worktrees/[^/]+/config\.worktree$"];

/// System folders a fenced session must not write: `at` and cron queues.
const SYSTEM_QUEUES: [&str; 2] = ["/private/var/at", "/usr/lib/cron"];

impl Plan {
    /// Whether every folder this plan opens is one it can safely open: a real folder (its own
    /// last part not a link), resolving to its resolved parent plus its own name, and neither
    /// one of Loomfox's own folders nor holding one.
    pub fn check(&self) -> Result<(), String> {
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
            if let Some(dir) = closed.iter().find(|dir| dir.starts_with(&resolved)) {
                return Err(format!("{} holds {}", path.display(), dir.display()));
            }
        }
        Ok(())
    }

    /// The Seatbelt profile and its parameters (`-D` pairs).
    pub fn profile(&self) -> (String, Vec<(String, String)>) {
        let mut params: Vec<(String, String)> = Vec::new();
        let mut param = |path: &Path| -> String {
            let key = format!("P{}", params.len());
            params.push((key.clone(), path.to_string_lossy().into_owned()));
            format!("(param \"{key}\")")
        };
        let paths = |list: &[&PathBuf]| both(&list.iter().map(|path| path.as_path()).collect::<Vec<_>>());
        let mut lines = vec!["(version 1)".to_string(), "(allow default)".to_string()];

        // Loomfox's own folders, closed both ways (later rules win in Seatbelt, so every
        // opening comes after this).
        let closed = paths(&[&self.root, &self.state, &self.host]);
        lines.push(rule("deny file-read* file-write*", closed.iter().map(|path| format!("(subpath {})", param(path)))));

        // What the session works in. Reading a folder's own entry (stat, realpath, getcwd)
        // along the way down to it, but not listing it.
        let writable_list: Vec<&PathBuf> = self.open.iter().chain(&self.git_dirs).chain(self.bot_folder.iter()).chain(self.tmp.iter()).collect();
        let opened = paths(&writable_list);
        let readable = paths(&self.read_only.iter().collect::<Vec<_>>());
        let mut walk: Vec<PathBuf> = opened.iter().chain(&readable).flat_map(|path| ancestors(path)).collect();
        walk.sort();
        walk.dedup();
        lines.push(rule("allow file-read-metadata", walk.iter().map(|path| format!("(literal {})", param(path)))));
        lines.push(rule("allow file-read* file-write*", opened.iter().map(|path| format!("(subpath {})", param(path)))));
        lines.push(rule("allow file-read* process-exec", readable.iter().map(|path| format!("(subpath {})", param(path)))));
        // The opened folders themselves stay where they are: none is removed, moved, or
        // replaced by something else under its name.
        lines.push(rule("deny file-write-unlink file-write-create", opened.iter().map(|path| format!("(literal {})", param(path)))));

        // Agent settings in any folder; the user's own agent folders open again after.
        lines.push(rule("deny file-write*", AGENT_FOLDERS.iter().map(|regex| format!("(regex #\"{regex}\")"))));
        let agent_homes = paths(&[&self.home.join(".claude"), &self.home.join(".codex")]);
        lines.push(rule("allow file-write*", agent_homes.iter().map(|path| format!("(subpath {})", param(path)))));
        lines.push(rule("deny file-write-unlink file-write-create", agent_homes.iter().map(|path| format!("(literal {})", param(path)))));

        // Read-only: agent settings, startup files, what the host keeps in git folders.
        let mut kept: Vec<PathBuf> = agent_settings(&self.home);
        kept.extend(startup_files(&self.home));
        if !self.claude_json_writable {
            kept.push(self.home.join(".claude.json"));
        }
        for dir in &self.git_dirs {
            kept.extend(["config", "config.worktree", "info/attributes", "hooks"].iter().map(|name| dir.join(name)));
        }
        let kept = paths(&kept.iter().collect::<Vec<_>>());
        let mut filters: Vec<String> = kept.iter().map(|path| format!("(subpath {})", param(path))).collect();
        for dir in &paths(&writable_list) {
            let dir = param(dir);
            filters.extend(GIT_KEPT.iter().map(|regex| format!("(require-all (subpath {dir}) (regex #\"{regex}\"))")));
        }
        for dir in paths(&self.git_dirs.iter().collect::<Vec<_>>()) {
            let dir = param(&dir);
            filters.push(format!("(require-all (subpath {dir}) (regex #\"/worktrees/[^/]+/config\\.worktree$\"))"));
        }
        filters.extend(SYSTEM_QUEUES.iter().map(|path| format!("(subpath \"{path}\")")));
        lines.push(rule("deny file-write*", filters.into_iter()));

        // Nothing closed or kept can be moved out from under its path.
        let mut guarded: Vec<PathBuf> = closed.iter().chain(&kept).flat_map(|path| ancestors(path)).collect();
        guarded.sort();
        guarded.dedup();
        lines.push(rule("deny file-write-unlink", guarded.iter().map(|path| format!("(literal {})", param(path)))));

        // Work stays inside the fence: no opening apps or documents, no Apple Events.
        lines.push("(deny lsopen)".into());
        lines.push("(deny appleevent-send)".into());
        lines.push("(deny mach-lookup (global-name \"com.apple.coreservices.appleevents\"))".into());

        // Unix sockets: the named ones, those in the session's own temp folder, DNS and the
        // launchd SSH agent. No socket is moved or linked in from elsewhere.
        lines.push("(deny network-outbound (remote unix-socket))".into());
        let mut sockets: Vec<String> = paths(&self.sockets.iter().collect::<Vec<_>>()).iter().map(|path| format!("(path-literal {})", param(path))).collect();
        let own = paths(&self.tmp.iter().collect::<Vec<_>>());
        sockets.extend(own.iter().map(|dir| format!("(subpath {})", param(dir))));
        sockets.push("(path-literal \"/private/var/run/mDNSResponder\")".into());
        sockets.push("(path-regex #\"^/private/tmp/com\\.apple\\.launchd\\.[^/]+/Listeners$\")".into());
        for socket in sockets {
            lines.push(format!("(allow network-outbound (remote unix-socket {socket}))"));
        }
        let outside = own.iter().map(|dir| format!("(require-not (subpath {}))", param(dir))).collect::<Vec<_>>().join(" ");
        lines.push(format!("(deny file-write-unlink (require-all (vnode-type SOCKET) {outside}))"));
        lines.push("(deny file-link (vnode-type SOCKET))".into());

        (lines.join("\n"), params)
    }

    /// `program args` run inside the fence: the program and arguments to start instead, once
    /// the plan passes [`Plan::check`].
    pub fn wrap(&self, program: &str, args: &[String]) -> Result<(String, Vec<String>), String> {
        self.check()?;
        let (profile, params) = self.profile();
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
