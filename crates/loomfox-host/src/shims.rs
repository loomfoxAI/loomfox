//! Loomfox's `claude` and `codex` wrappers, first on PATH in every terminal tab the host starts,
//! so an agent typed by hand into a tab reports its events through the same hooks as one Loomfox
//! launched.
//!
//! Each wrapper is a two-line script that runs this executable's `shim` helper:
//!
//! ```text
//! #!/bin/sh
//! exec '/Applications/Loomfox.app/Contents/MacOS/loomfox-app' shim claude "$@"
//! ```
//!
//! `shim` finds the real program further down PATH ([`which_real`], never a wrapper) and runs it
//! with Loomfox's hooks pointed at the tab's session file (`LOOMFOX_SESSION`): `--settings` for
//! Claude Code (merged with any `--settings` given), `-c notify=…` for Codex. With no session, or
//! when Loomfox already added the hooks (`LOOMFOX_HOOKED` names this session), it runs the real
//! program unchanged. The helpers `which-real` and `hook-settings` print what `shim` uses.
//!
//! A login zsh rereads the user's files, which often put their own folders first on PATH again,
//! so a zsh tab gets a `ZDOTDIR` whose files source the user's own (from `LOOMFOX_USER_ZDOTDIR`,
//! else `$HOME`) and then put the wrappers first.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use loomfox_agents::hook;
use serde_json::{Value, json};

/// The agents that get a wrapper.
pub const AGENTS: [&str; 2] = ["claude", "codex"];

/// Set on an agent that already has Loomfox's hooks, to the session file they write: a wrapper
/// it meets (its own `claude`, or Loomfox's launch through the login shell) adds none again.
pub const HOOKED: &str = "LOOMFOX_HOOKED";

/// The wrappers' folder: `shims` in `LOOMFOX_STATE_DIR`, else in the app's state folder.
pub fn dir() -> Option<PathBuf> {
    std::env::var_os("LOOMFOX_STATE_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(loomfox_core::platform::state_dir)
        .map(|dir| dir.join("shims"))
}

/// The helpers' subcommands: `shim AGENT [ARGS…]`, `which-real NAME`, `hook-settings AGENT`.
/// None when `args` is none of them; else what to print, or an error.
pub fn run(args: &[String]) -> Option<Result<String, String>> {
    let (first, rest) = args.split_first()?;
    Some(match first.as_str() {
        "which-real" => match rest {
            [name] => which_real(name, &path_var()).map(|real| real.to_string_lossy().into_owned()).ok_or_else(|| not_found(name)),
            _ => Err("usage: which-real NAME".into()),
        },
        "hook-settings" => match (rest.first().map(String::as_str), session()) {
            (Some(agent), Some(session)) => hook_option(agent, &session, &[]).map(|(_, value)| value).ok_or_else(|| format!("no hooks for {agent}")),
            (Some(_), None) => Err("LOOMFOX_SESSION is not set".into()),
            (None, _) => Err("usage: hook-settings claude|codex".into()),
        },
        "shim" => match rest.split_first() {
            Some((agent, args)) => exec(agent, args),
            None => Err("usage: shim AGENT [ARGS…]".into()),
        },
        _ => return None,
    })
}

fn not_found(name: &str) -> String {
    format!("`{name}` is not on your PATH (Loomfox's wrapper looked past itself). Install it, then open a new tab.")
}

fn path_var() -> String {
    std::env::var("PATH").unwrap_or_default()
}

/// The tab's session file, unless Loomfox already hooked an agent to it.
fn session() -> Option<PathBuf> {
    let session = std::env::var("LOOMFOX_SESSION").ok().filter(|session| !session.is_empty())?;
    (std::env::var(HOOKED).ok().as_deref() != Some(session.as_str())).then(|| PathBuf::from(session))
}

/// The first `name` on `path` that isn't one of Loomfox's wrappers: neither in the wrappers'
/// folder nor a script that runs `shim`.
pub fn which_real(name: &str, path: &str) -> Option<PathBuf> {
    let shims = dir().and_then(|dir| dir.canonicalize().ok());
    std::env::split_paths(path).filter(|folder| !folder.as_os_str().is_empty()).map(|folder| folder.join(name)).find(|candidate| {
        let Ok(real) = candidate.canonicalize() else { return false };
        if shims.as_ref().is_some_and(|shims| real.starts_with(shims)) || is_wrapper(&real) {
            return false;
        }
        executable(&real)
    })
}

fn is_wrapper(file: &Path) -> bool {
    std::fs::metadata(file).is_ok_and(|meta| meta.len() < 1024) && std::fs::read_to_string(file).is_ok_and(|text| text.contains(MARK))
}

#[cfg(unix)]
fn executable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(file: &Path) -> bool {
    file.is_file()
}

/// The option that gives `agent` Loomfox's hooks for `session`, with any `--settings` already in
/// `args` merged into Claude Code's. None for an agent with no hooks.
fn hook_option(agent: &str, session: &Path, args: &[String]) -> Option<(&'static str, String)> {
    let exe = std::env::current_exe().ok()?;
    match agent {
        "claude" => {
            let given = given_settings(args).into_iter().fold(json!({}), |into, more| crate::launch::merge_settings(into, &more));
            Some(("--settings", crate::launch::merge_settings(given, &hook::claude_settings(&exe, session)).to_string()))
        },
        "codex" => Some(("-c", hook::codex_notify_override(&exe, session))),
        _ => None,
    }
}

/// The values of each `--settings` in `args` that is JSON (a settings file's path is left as is).
fn given_settings(args: &[String]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let value = match arg.strip_prefix("--settings=") {
            Some(value) => Some(value.to_string()),
            None if arg == "--settings" => iter.next().cloned(),
            None => None,
        };
        if let Some(value) = value.and_then(|value| serde_json::from_str::<Value>(&value).ok()).filter(Value::is_object) {
            out.push(value);
        }
    }
    out
}

/// `args` with each JSON `--settings` taken out (it is merged into Loomfox's).
fn without_json_settings(args: &[String]) -> Vec<String> {
    let json = |value: &str| serde_json::from_str::<Value>(value).is_ok_and(|value| value.is_object());
    let mut out = Vec::new();
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        if arg.strip_prefix("--settings=").is_some_and(json) {
            continue;
        }
        if arg == "--settings" && iter.peek().is_some_and(|value| json(value)) {
            iter.next();
            continue;
        }
        out.push(arg.clone());
    }
    out
}

/// What a wrapper runs: the real program, its arguments, and what to set in its environment.
pub type Command = (PathBuf, Vec<String>, Vec<(String, String)>);

/// What `shim agent args` runs.
pub fn command(agent: &str, args: &[String], path: &str, session: Option<&Path>) -> Result<Command, String> {
    let real = which_real(agent, path).ok_or_else(|| not_found(agent))?;
    let Some((session, (option, value))) = session.and_then(|session| Some((session, hook_option(agent, session, args)?))) else {
        return Ok((real, args.to_vec(), Vec::new()));
    };
    let rest = if agent == "claude" { without_json_settings(args) } else { args.to_vec() };
    let argv = [option.to_string(), value].into_iter().chain(rest).collect();
    Ok((real, argv, vec![(HOOKED.to_string(), session.to_string_lossy().into_owned())]))
}

#[cfg(unix)]
fn exec(agent: &str, args: &[String]) -> Result<String, String> {
    use std::os::unix::process::CommandExt;
    let (real, argv, env) = command(agent, args, &path_var(), session().as_deref())?;
    // Only returns on failure.
    let error = loomfox_core::platform::command(&real).arg0(agent).args(argv).envs(env).exec();
    Err(format!("could not start {}: {error}", real.display()))
}

#[cfg(not(unix))]
fn exec(_agent: &str, _args: &[String]) -> Result<String, String> {
    Err("Loomfox's agent wrappers are for macOS and Linux".into())
}

/// Every wrapper script contains this, so [`which_real`] never picks one.
const MARK: &str = "loomfox-shim";

/// Writes the wrappers (and the zsh files) for `exe` into [`dir`], rewriting any that differ.
/// The folder, or None when there is no state folder or it can't be written.
#[cfg(unix)]
pub fn install(exe: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let dir = dir()?;
    std::fs::create_dir_all(dir.join("zsh")).ok()?;
    let write = |file: PathBuf, text: String, mode: u32| -> Option<()> {
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
            let temp = file.with_extension("new");
            std::fs::write(&temp, &text).ok()?;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode)).ok()?;
            std::fs::rename(&temp, &file).ok()?;
        }
        Some(())
    };
    let exe = hook::sh_quote(&exe.to_string_lossy());
    for agent in AGENTS {
        write(dir.join(agent), format!("#!/bin/sh\n# {MARK}: Loomfox's hooks for this tab's session, then the real {agent}.\nexec {exe} shim {agent} \"$@\"\n"), 0o755)?;
    }
    for (name, last) in [(".zshenv", false), (".zprofile", false), (".zshrc", true), (".zlogin", true)] {
        write(dir.join("zsh").join(name), zsh_file(name, last), 0o644)?;
    }
    Some(dir)
}

/// One of the zsh files: the user's own of that name with their `ZDOTDIR`, then (for the last
/// ones read) the wrappers first on PATH. After `.zlogin` the user's `ZDOTDIR` is back.
#[cfg(unix)]
fn zsh_file(name: &str, last: bool) -> String {
    let mut text = format!(
        "# {MARK}: the user's own {name}, then Loomfox's agent wrappers first on PATH.\n\
         LOOMFOX_ZDOTDIR=\"$ZDOTDIR\"\n\
         ZDOTDIR=\"${{LOOMFOX_USER_ZDOTDIR:-$HOME}}\"\n\
         [ -r \"$ZDOTDIR/{name}\" ] && . \"$ZDOTDIR/{name}\"\n\
         LOOMFOX_USER_ZDOTDIR=\"$ZDOTDIR\"\n\
         ZDOTDIR=\"$LOOMFOX_ZDOTDIR\"\n"
    );
    if last {
        text.push_str("[ -n \"$LOOMFOX_SHIMS\" ] && path=(\"$LOOMFOX_SHIMS\" ${path:#$LOOMFOX_SHIMS})\n");
    }
    if name == ".zlogin" {
        text.push_str("ZDOTDIR=\"$LOOMFOX_USER_ZDOTDIR\"\n");
    }
    text
}

/// What a tab's environment gets on top of `env` so the wrappers in `shims` come first:
/// `LOOMFOX_SHIMS`, PATH (from `env`, else this process's) with them first, and for a zsh
/// `program` the `ZDOTDIR` that keeps them first after the user's own files.
pub fn tab_env(env: &HashMap<String, String>, program: &str, shims: &Path) -> Vec<(String, String)> {
    let shims_text = shims.to_string_lossy().into_owned();
    let path = env.get("PATH").cloned().unwrap_or_else(path_var);
    let rest = std::env::split_paths(&path).filter(|folder| folder != shims);
    let path = std::env::join_paths(std::iter::once(shims.to_path_buf()).chain(rest)).map(|path| path.to_string_lossy().into_owned()).unwrap_or(path);
    let mut out = vec![("LOOMFOX_SHIMS".to_string(), shims_text), ("PATH".to_string(), path)];
    let zsh = Path::new(program).file_name().is_some_and(|name| name == "zsh");
    if zsh {
        let user = env.get("ZDOTDIR").cloned().or_else(|| std::env::var("ZDOTDIR").ok()).filter(|dir| !dir.is_empty() && Path::new(dir) != shims.join("zsh"));
        if let Some(user) = user {
            out.push(("LOOMFOX_USER_ZDOTDIR".to_string(), user));
        }
        out.push(("ZDOTDIR".to_string(), shims.join("zsh").to_string_lossy().into_owned()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_settings_are_merged_and_taken_out() {
        let args: Vec<String> = ["--settings", r#"{"model":"opus"}"#, "--resume", "abc", "--settings=/tmp/s.json"].iter().map(|arg| arg.to_string()).collect();
        assert_eq!(given_settings(&args), vec![json!({"model": "opus"})]);
        assert_eq!(without_json_settings(&args), vec!["--resume", "abc", "--settings=/tmp/s.json"]);
    }

    /// The wrapper skips itself (a script that runs `shim`, wherever it is) and gives Codex its
    /// notify hook, Claude Code its settings, nothing without a session.
    #[cfg(unix)]
    #[test]
    fn the_wrapper_finds_the_real_agent_and_adds_its_hooks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (wrappers, bin) = (dir.path().join("wrappers"), dir.path().join("bin"));
        for (folder, text) in [(&wrappers, format!("#!/bin/sh\n# {MARK}\nexec loomfox shim codex \"$@\"\n")), (&bin, "#!/bin/sh\necho real\n".to_string())] {
            std::fs::create_dir_all(folder).unwrap();
            for agent in AGENTS {
                std::fs::write(folder.join(agent), &text).unwrap();
                std::fs::set_permissions(folder.join(agent), std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let path = std::env::join_paths([&wrappers, &bin]).unwrap().to_string_lossy().into_owned();
        assert_eq!(which_real("codex", &path).unwrap(), bin.join("codex"));
        assert_eq!(which_real("codex", &wrappers.to_string_lossy()), None, "never itself");
        let session = dir.path().join("s.jsonl");
        let (real, argv, env) = command("codex", &["resume".into(), "--last".into()], &path, Some(&session)).unwrap();
        assert_eq!(real, bin.join("codex"));
        assert_eq!(argv[0], "-c");
        assert!(argv[1].starts_with("notify=[") && argv[1].contains(&*session.to_string_lossy()), "{}", argv[1]);
        assert_eq!(argv[2..], ["resume", "--last"]);
        assert_eq!(env, vec![(HOOKED.to_string(), session.to_string_lossy().into_owned())]);
        let (_, argv, _) = command("claude", &["--settings".into(), r#"{"model":"opus"}"#.into(), "-p".into()], &path, Some(&session)).unwrap();
        let settings: Value = serde_json::from_str(&argv[1]).unwrap();
        assert_eq!((argv[0].as_str(), settings["model"].as_str(), argv[2].as_str()), ("--settings", Some("opus"), "-p"));
        assert!(settings["hooks"]["Stop"].is_array());
        let (_, argv, env) = command("claude", &["-p".into()], &path, None).unwrap();
        assert_eq!((argv, env), (vec!["-p".to_string()], Vec::new()));
    }

    #[test]
    #[cfg(unix)]
    fn a_zsh_tab_gets_the_wrappers_first_after_its_own_files() {
        let shims = Path::new("/state/shims");
        let env = HashMap::from([("PATH".to_string(), "/opt/homebrew/bin:/state/shims:/usr/bin".to_string())]);
        let added: HashMap<String, String> = tab_env(&env, "/bin/zsh", shims).into_iter().collect();
        assert_eq!(added["PATH"], "/state/shims:/opt/homebrew/bin:/usr/bin");
        assert_eq!(added["ZDOTDIR"], "/state/shims/zsh");
        assert_eq!(added["LOOMFOX_SHIMS"], "/state/shims");
        let bash: HashMap<String, String> = tab_env(&env, "/bin/bash", shims).into_iter().collect();
        assert!(!bash.contains_key("ZDOTDIR"));
        let rc = zsh_file(".zlogin", true);
        assert!(rc.contains(". \"$ZDOTDIR/.zlogin\"") && rc.contains("path=(\"$LOOMFOX_SHIMS\"") && rc.ends_with("ZDOTDIR=\"$LOOMFOX_USER_ZDOTDIR\"\n"));
        assert!(!zsh_file(".zshenv", false).contains("path=("));
    }
}
