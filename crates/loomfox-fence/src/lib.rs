//! Prototype of the fence the session host puts around every agent session it starts.
//!
//! A bot keeps working as you: project folders, git, sign-ins and the network stay open. The
//! fence closes only:
//! - Loomfox's own folders (the Loomfox folder with its records, the app's state folder, the
//!   session host's folder), for reading and writing, except the worktrees the session works in
//!   and the bot's own notes folder. What a bot posts, mails or asks goes to the host over its
//!   socket, and only the host writes records.
//! - Agent settings that could plant something that later runs outside the fence: Claude Code's
//!   settings, hooks, plugins, agents and commands; Codex's config and rules. They become
//!   read-only; sign-in tokens, history and temp files stay writable.
//! - Asking an outside program to do the work: opening apps (LaunchServices), Apple Events,
//!   launchd jobs, LaunchAgents, `at` and cron, and Unix sockets other than the ones named.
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
    /// their `hooks/`.
    pub git_dirs: Vec<PathBuf>,
    /// Read-only (and runnable) things the agent's launch needs from closed folders: the shims,
    /// the session's skills plugin and the skill folders it links to, its MCP config.
    pub read_only: Vec<PathBuf>,
    /// The bot's own notes, shared by its Claude Code and Codex sessions, closed to other bots
    /// (they live under the closed Loomfox folder, so only this plan opens them).
    pub bot_folder: Option<PathBuf>,
    /// Unix sockets the session may connect to (the host's, the app's browser and simulator
    /// sockets). DNS, the SSH agent and the GPG agent are always allowed.
    pub sockets: Vec<PathBuf>,
    /// The session's own temp folder (its `TMPDIR`), read and write. Sockets there and in the
    /// open folders may be connected to: they are the session's own (a dev server, a language
    /// server), never an outside program's.
    pub tmp: Option<PathBuf>,
}

/// The agent settings a fenced session may read but not change, under `home`. Folders close
/// with everything in them. Left writable on purpose: `~/.claude.json` (Claude Code rewrites it
/// as it runs, but it also holds user-scope MCP servers: an open decision), Claude Code's
/// history, todos and shell snapshots, and Codex's `auth.json`, sessions, logs and history.
pub fn agent_settings(home: &Path) -> Vec<PathBuf> {
    let claude = home.join(".claude");
    let codex = home.join(".codex");
    let mut out: Vec<PathBuf> = ["settings.json", "settings.local.json", "hooks", "plugins", "agents", "commands", "skills", "output-styles", "CLAUDE.md"]
        .iter()
        .map(|name| claude.join(name))
        .collect();
    out.extend(["config.toml", "rules", "hooks.json", "AGENTS.md", "prompts", "skills"].iter().map(|name| codex.join(name)));
    out.extend(["Library/LaunchAgents"].iter().map(|name| home.join(name)));
    out
}

/// Project-level agent settings inside the folders a session may write, matched anywhere:
/// a bot could otherwise leave hooks or MCP servers that your own unfenced agent loads later.
/// The `.claude` and `.git` entries themselves are closed too: a folder made elsewhere and
/// moved into place (or a `.git` file pointing at other hooks) would pass every rule about
/// what is inside them.
const PROJECT_SETTINGS: [&str; 6] = [
    r"/\.claude$",
    r"/\.claude/settings(\.local)?\.json$",
    r"/\.claude/(hooks|agents|commands)(/|$)",
    r"/\.mcp\.json$",
    r"/\.codex(/|$)",
    r"/\.git$",
];

/// System folders a fenced session must not write: `at` and cron queues.
const SYSTEM_QUEUES: [&str; 2] = ["/private/var/at", "/usr/lib/cron"];

impl Plan {
    /// The Seatbelt profile and its parameters (`-D` pairs).
    pub fn profile(&self) -> (String, Vec<(String, String)>) {
        let mut params: Vec<(String, String)> = Vec::new();
        let mut param = |path: &Path| -> String {
            let key = format!("P{}", params.len());
            params.push((key.clone(), path.to_string_lossy().into_owned()));
            format!("(param \"{key}\")")
        };
        let mut lines = vec!["(version 1)".to_string(), "(allow default)".to_string()];

        // Loomfox's own folders, closed both ways (later rules win in Seatbelt, so every
        // opening comes after this).
        let closed: Vec<PathBuf> = both(&[&self.root, &self.state, &self.host]);
        lines.push(rule("deny file-read* file-write*", closed.iter().map(|path| format!("(subpath {})", param(path)))));

        // What the session works in. Reading a folder's own entry (stat, realpath, getcwd)
        // along the way down to it, but not listing it.
        let mut opened: Vec<PathBuf> = both(&self.open.iter().chain(&self.git_dirs).chain(self.bot_folder.iter()).chain(self.tmp.iter()).map(PathBuf::as_path).collect::<Vec<_>>());
        let readable = both(&self.read_only.iter().map(PathBuf::as_path).collect::<Vec<_>>());
        let mut walk: Vec<PathBuf> = opened.iter().chain(&readable).flat_map(|path| ancestors(path)).collect();
        walk.sort();
        walk.dedup();
        lines.push(rule("allow file-read-metadata", walk.iter().map(|path| format!("(literal {})", param(path)))));
        opened.sort();
        opened.dedup();
        lines.push(rule("allow file-read* file-write*", opened.iter().map(|path| format!("(subpath {})", param(path)))));
        lines.push(rule("allow file-read* process-exec", readable.iter().map(|path| format!("(subpath {})", param(path)))));

        // Agent settings, and git hooks of the shared git folders: read-only.
        let settings = both(&agent_settings(&self.home).iter().map(PathBuf::as_path).collect::<Vec<_>>());
        let hooks: Vec<PathBuf> = both(&self.git_dirs.iter().map(|dir| dir.join("hooks")).collect::<Vec<_>>().iter().map(PathBuf::as_path).collect::<Vec<_>>());
        let mut filters: Vec<String> = settings.iter().chain(&hooks).map(|path| format!("(subpath {})", param(path))).collect();
        for dir in both(&self.open.iter().map(PathBuf::as_path).collect::<Vec<_>>()) {
            let dir = param(&dir);
            filters.extend(PROJECT_SETTINGS.iter().map(|regex| format!("(require-all (subpath {dir}) (regex #\"{regex}\"))")));
        }
        filters.extend(SYSTEM_QUEUES.iter().map(|path| format!("(subpath \"{path}\")")));
        lines.push(rule("deny file-write*", filters.into_iter()));

        // Nothing closed can be moved out from under its path: renaming `~/.claude` away, or
        // `~/Library/Application Support`, would leave what's inside open under the new name.
        let mut guarded: Vec<PathBuf> = closed.iter().chain(&settings).chain(&hooks).flat_map(|path| ancestors(path)).collect();
        guarded.sort();
        guarded.dedup();
        lines.push(rule("deny file-write-unlink", guarded.iter().map(|path| format!("(literal {})", param(path)))));

        // No outside program does the work: no opening apps or documents through
        // LaunchServices, no Apple Events (and no reaching the service that carries them).
        // launchd already refuses job submissions from any sandboxed process.
        lines.push("(deny lsopen)".into());
        lines.push("(deny appleevent-send)".into());
        lines.push("(deny mach-lookup (global-name \"com.apple.coreservices.appleevents\"))".into());

        // Unix sockets: only the named ones, DNS, the SSH agent and the GPG agent. A server
        // outside the fence (tmux, screen, Docker, another app) would run what it is sent.
        lines.push("(deny network-outbound (remote unix-socket))".into());
        let mut sockets: Vec<String> = both(&self.sockets.iter().map(PathBuf::as_path).collect::<Vec<_>>()).iter().map(|path| format!("(path-literal {})", param(path))).collect();
        for dir in both(&self.open.iter().chain(self.tmp.iter()).map(PathBuf::as_path).collect::<Vec<_>>()) {
            sockets.push(format!("(subpath {})", param(&dir)));
        }
        sockets.push("(path-literal \"/private/var/run/mDNSResponder\")".into());
        sockets.push("(path-regex #\"^/private/tmp/com\\.apple\\.launchd\\.[^/]+/Listeners$\")".into());
        let gnupg = real(&self.home.join(".gnupg"));
        sockets.push(format!("(path-regex #\"^{}/S\\.gpg-agent\")", regex_escape(&gnupg.to_string_lossy())));
        for socket in sockets {
            lines.push(format!("(allow network-outbound (remote unix-socket {socket}))"));
        }

        (lines.join("\n"), params)
    }

    /// `program args` run inside the fence: the program and arguments to start instead.
    pub fn wrap(&self, program: &str, args: &[String]) -> (String, Vec<String>) {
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
        (SANDBOX_EXEC.to_string(), out)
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

fn regex_escape(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, ch| {
        if "\\.^$|?*+()[]{}".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
        out
    })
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
