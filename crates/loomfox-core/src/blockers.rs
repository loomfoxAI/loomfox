//! What git and macOS return when they stop a bot, read into plain words: a git fetch, push or
//! clone that failed on a certificate or a sign-in ([`git_problem`]), and macOS keeping Loomfox
//! out of a protected folder ([`macos_blocked`]). Each becomes an access request in Needs you
//! (`approval::blocks`); a network that is simply down raises nothing.
//!
//! "Use my shell's setup" ([`use_shell_setup`]): opened from the Dock, Loomfox doesn't see the
//! proxy and certificate settings your login shell sets. For one project, on your say, git
//! uses them ([`shell_setup_for`]). Only your choice is kept, in Loomfox's own state by the
//! project's folder (never a folder git or an agent writes); the values themselves, which can
//! carry a proxy's password, are read from your shell when git needs them and never written.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Why git couldn't reach a host, in a way you can fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitProblem {
    /// The host's certificate isn't one this Mac's git trusts (a company proxy or VPN).
    Certificate,
    /// An HTTPS sign-in failed or was never given.
    SignIn,
    /// The SSH key was refused, or the host key isn't known.
    SshKey,
}

impl GitProblem {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Certificate => "certificate",
            Self::SignIn => "sign_in",
            Self::SshKey => "ssh_key",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Certificate, Self::SignIn, Self::SshKey].into_iter().find(|problem| problem.as_str() == text)
    }
}

/// What git's own words (`said`, its stderr) say went wrong: None for anything else, a network
/// that is down included (Loomfox retries that quietly).
pub fn git_problem(said: &str) -> Option<GitProblem> {
    let text = said.to_ascii_lowercase();
    let any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
    if any(&[
        "ssl certificate problem",
        "server certificate verification failed",
        "unable to get local issuer certificate",
        "self signed certificate",
        "self-signed certificate",
        "certificate verify failed",
        "certificate has expired",
    ]) {
        return Some(GitProblem::Certificate);
    }
    if any(&["permission denied (publickey", "host key verification failed", "no matching host key"]) {
        return Some(GitProblem::SshKey);
    }
    if any(&[
        "authentication failed",
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
        "invalid username or password",
        "http basic: access denied",
        "the requested url returned error: 401",
        "the requested url returned error: 403",
    ]) {
        return Some(GitProblem::SignIn);
    }
    None
}

/// The host in a URL or an scp-style remote (`git@github.com:o/n.git`): the authority cut at
/// its first '/', '?', '#', quote or space before any user name is dropped.
fn host_of(text: &str) -> Option<String> {
    let rest = text.split_once("://").map_or(text, |(_, rest)| rest);
    let end = rest.find(|c: char| matches!(c, '/' | '?' | '#' | '\'' | '"') || c.is_whitespace()).unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host: String = authority.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).collect();
    (host.contains('.')).then_some(host)
}

/// The host git couldn't reach: `url`'s, the remote Loomfox itself resolved, when it has one;
/// else the one git names in what it said ("unable to access 'https://github.com/o/n.git/'",
/// "git@github.com: Permission denied"). Lines the server sent (`remote: …`) never count.
pub fn git_host(said: &str, url: Option<&str>) -> Option<String> {
    if let Some(host) = url.and_then(host_of) {
        return Some(host);
    }
    said.lines().filter(|line| !line.trim_start().starts_with("remote:")).find_map(|line| {
        if let Some(start) = line.find("://") {
            let begin = line[..start].rfind(|c: char| c == '\'' || c == '"' || c.is_whitespace()).map_or(0, |at| at + 1);
            if let Some(host) = host_of(&line[begin..]) {
                return Some(host);
            }
        }
        let (user, rest) = line.split_once('@')?;
        // "git@github.com: Permission denied": a user name with nothing but letters before it.
        if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
            return None;
        }
        let host: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).collect();
        host.contains('.').then_some(host)
    })
}

/// The proxy and certificate settings your login shell gives programs, for git.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellSetup {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proxy: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub no_proxy: String,
    /// A CA bundle file (`SSL_CERT_FILE`, `GIT_SSL_CAINFO`, `CURL_CA_BUNDLE`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ca_file: String,
}

impl ShellSetup {
    pub fn is_empty(&self) -> bool {
        self.proxy.is_empty() && self.ca_file.is_empty()
    }

    /// "HTTPS_PROXY and SSL_CERT_FILE": what it sets, by the names your shell uses.
    pub fn names(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if !self.proxy.is_empty() {
            names.push("HTTPS_PROXY");
        }
        if !self.ca_file.is_empty() {
            names.push("SSL_CERT_FILE");
        }
        names
    }
}

/// The file in Loomfox's own state with the projects whose git uses your shell's setup: their
/// folders only, never the setup.
const SHELL_SETUP_FILE: &str = "git-shell.json";

fn project_key(project: &Path) -> String {
    project.canonicalize().unwrap_or_else(|_| project.to_path_buf()).to_string_lossy().into_owned()
}

/// The projects you chose it for. An entry from an older Loomfox that kept the setup itself
/// (a proxy with its password) is turned into the choice alone, and the file is written again
/// at once, for you only.
fn read_setups() -> serde_json::Map<String, serde_json::Value> {
    let mut all = crate::git::state_file(SHELL_SETUP_FILE)
        .and_then(|file| crate::read_regular(&file))
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let mut old = false;
    for value in all.values_mut() {
        if !value.is_boolean() {
            *value = serde_json::Value::Bool(true);
            old = true;
        }
    }
    if old && let Err(error) = write_setups(all.clone()) {
        eprintln!("loomfox: couldn't rewrite {SHELL_SETUP_FILE}: {error}");
    }
    all
}

fn write_setups(all: serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
    let file = crate::git::state_file(SHELL_SETUP_FILE).ok_or("No folder for Loomfox's own settings: set HOME.")?;
    crate::approval::command::write_private(&file, &serde_json::Value::Object(all))
}

/// Reads [`ShellSetup`] from `env`, a login shell's environment as `NAME=value` lines.
pub fn parse_shell_env(env: &str) -> ShellSetup {
    let get = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| env.lines().find_map(|line| line.strip_prefix(&format!("{name}=")).map(str::trim).filter(|value| !value.is_empty())))
            .unwrap_or_default()
            .to_string()
    };
    ShellSetup {
        proxy: get(&["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"]),
        no_proxy: get(&["NO_PROXY", "no_proxy"]),
        ca_file: get(&["GIT_SSL_CAINFO", "SSL_CERT_FILE", "CURL_CA_BUNDLE", "REQUESTS_CA_BUNDLE"]),
    }
}

#[cfg(test)]
thread_local! {
    /// The login shell's environment, for tests.
    pub(crate) static SHELL_ENV_HERE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// How long a read of your shell's setup is used before it is read again.
const SHELL_SETUP_FOR: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Your shell's setup, as last read (at most [`SHELL_SETUP_FOR`] ago): starting a login shell
/// for every git call would be slow. Kept in memory only.
fn current_shell_setup() -> ShellSetup {
    #[cfg(test)]
    if let Some(env) = SHELL_ENV_HERE.with(|env| env.borrow().clone()) {
        return parse_shell_env(&env);
    }
    static LAST: std::sync::Mutex<Option<(std::time::Instant, ShellSetup)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, setup)) = last.as_ref()
        && at.elapsed() < SHELL_SETUP_FOR
    {
        return setup.clone();
    }
    let setup = read_shell_setup();
    *last = Some((std::time::Instant::now(), setup.clone()));
    setup
}

/// Your login shell's [`ShellSetup`], read now (between markers: startup files may print).
pub fn read_shell_setup() -> ShellSetup {
    if cfg!(windows) {
        let env: String = std::env::vars().map(|(name, value)| format!("{name}={value}\n")).collect();
        return parse_shell_env(&env);
    }
    let shell = std::env::var("SHELL").ok().filter(|shell| !shell.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    let Ok(output) = crate::platform::command(shell).args(["-lc", "printf '__LOOMFOX_ENV__'; env; printf '__LOOMFOX_ENV__'"]).output() else {
        return ShellSetup::default();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut parts = text.split("__LOOMFOX_ENV__");
    parts.next();
    parse_shell_env(parts.next().unwrap_or_default())
}

/// The project folder (with its `project.toml`) that a repository or a task's folder belongs
/// to, by Loomfox's own layout only: `projects/{id}/repo`, `projects/{id}/work/{task}`. Never a
/// folder inside the repository, which could carry files of its own.
fn project_of(dir: &Path) -> Option<PathBuf> {
    let project = if dir.file_name().is_some_and(|name| name == "repo") {
        dir.parent()?
    } else if dir.parent().and_then(Path::file_name).is_some_and(|name| name == "work") {
        dir.parent()?.parent()?
    } else {
        return None;
    };
    project.join("project.toml").is_file().then(|| project.to_path_buf())
}

/// Your shell's setup, read from it now, when you chose it for the project `dir` belongs to.
pub fn shell_setup_for(dir: &Path) -> Option<ShellSetup> {
    let project = project_of(dir)?;
    read_setups().get(&project_key(&project))?;
    Some(current_shell_setup()).filter(|setup| !setup.is_empty())
}

/// Git in project `project` (its folder) uses your shell's setup from now on: what it sets now.
/// Only the choice is kept.
pub fn use_shell_setup(project: &Path) -> Result<ShellSetup, String> {
    if !project.join("project.toml").is_file() {
        return Err(format!("{} isn't a project folder.", project.display()));
    }
    let setup = current_shell_setup();
    if setup.is_empty() {
        return Err("Your login shell sets no proxy or certificate file for git to use.".into());
    }
    let mut all = read_setups();
    all.insert(project_key(project), serde_json::Value::Bool(true));
    write_setups(all)?;
    Ok(setup)
}

/// Git in project `project` stops using your shell's setup.
pub fn forget_shell_setup(project: &Path) -> Result<(), String> {
    let mut all = read_setups();
    if all.remove(&project_key(project)).is_some() {
        write_setups(all)?;
    }
    Ok(())
}

/// Whether git in project `project` uses your shell's setup.
pub fn uses_shell_setup(project: &Path) -> bool {
    read_setups().contains_key(&project_key(project))
}

/// The folders macOS keeps private until you let an app in, under `home`, by name.
pub fn protected_folder(path: &Path, home: &Path) -> Option<&'static str> {
    [("Documents", "Documents"), ("Desktop", "Desktop"), ("Downloads", "Downloads"), ("Library/Mobile Documents", "iCloud Drive")]
        .into_iter()
        .find(|(folder, _)| path.starts_with(home.join(folder)))
        .map(|(_, name)| name)
}

/// EPERM: "Operation not permitted", what macOS returns for a folder it keeps private.
const EPERM: i32 = 1;

/// Whether `error`, met reading `path`, is macOS keeping Loomfox out of a protected folder
/// under `home`: which folder, by name.
pub fn blocked_by(error: &std::io::Error, path: &Path, home: &Path) -> Option<&'static str> {
    (cfg!(target_os = "macos") && error.raw_os_error() == Some(EPERM)).then(|| protected_folder(path, home)).flatten()
}

thread_local! {
    static PRETEND_BLOCKED_HERE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// For other crates' tests: macOS keeps Loomfox out of `folder` (and what is in it) on this
/// thread, as Documents. None lifts it.
pub fn pretend_macos_blocks_on_this_thread(folder: Option<PathBuf>) {
    PRETEND_BLOCKED_HERE.with(|here| *here.borrow_mut() = folder);
}

/// Whether macOS keeps Loomfox out of `path` now: the protected folder's name, when it does.
pub fn macos_blocked(path: &Path) -> Option<&'static str> {
    if PRETEND_BLOCKED_HERE.with(|here| here.borrow().as_ref().is_some_and(|folder| path.starts_with(folder))) {
        return Some("Documents");
    }
    let home = crate::platform::home().map(PathBuf::from)?;
    let error = std::fs::read_dir(path).err()?;
    blocked_by(&error, path, &home)
}

/// System Settings at Privacy & Security › Files and Folders.
pub const FILES_AND_FOLDERS_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders";
/// System Settings at Privacy & Security › Full Disk Access.
pub const FULL_DISK_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_words_become_problems() {
        let cert = "fatal: unable to access 'https://github.com/opensource-co/forge.git/': SSL certificate problem: unable to get local issuer certificate";
        assert_eq!(git_problem(cert), Some(GitProblem::Certificate));
        assert_eq!(git_host(cert, None).as_deref(), Some("github.com"));
        assert_eq!(git_problem("fatal: could not read Username for 'https://github.com': terminal prompts disabled"), Some(GitProblem::SignIn));
        let ssh = "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.";
        assert_eq!(git_problem(ssh), Some(GitProblem::SshKey));
        assert_eq!(git_host(ssh, None).as_deref(), Some("github.com"));
        assert_eq!(git_problem("fatal: unable to access 'https://github.com/o/n/': Could not resolve host: github.com"), None);
        assert_eq!(git_problem("origin didn't answer within 8s"), None);
        assert_eq!(git_host("nothing here", Some("git@gitlab.example.com:o/n.git")).as_deref(), Some("gitlab.example.com"));
    }

    #[test]
    fn the_host_is_the_remotes_never_what_a_server_says() {
        // The remote Loomfox resolved wins over anything in git's words.
        let said = "fatal: unable to access 'https://evil.example/x': SSL certificate problem";
        assert_eq!(git_host(said, Some("https://github.com/o/n.git")).as_deref(), Some("github.com"));
        // A user name or password in the URL, or an '@' in its path, never moves the host.
        assert_eq!(git_host("unable to access 'https://user:p@ss@github.com/o/n.git/'", None).as_deref(), Some("github.com"));
        assert_eq!(git_host("unable to access 'https://github.com/o/n@evil.example/'", None).as_deref(), Some("github.com"));
        assert_eq!(git_host("x", Some("https://github.com/a?b=c@evil.example")).as_deref(), Some("github.com"));
        // What the server sends ("remote: …") is ignored.
        let remote = "remote: please visit https://phish.example/login\nfatal: Authentication failed for 'https://github.com/o/n.git/'";
        assert_eq!(git_host(remote, None).as_deref(), Some("github.com"));
        assert_eq!(git_host("remote: git@phish.example: hi", None), None);
    }

    #[test]
    fn the_shell_setup_is_read_and_kept_per_project() {
        let env = "PATH=/bin\nhttps_proxy=http://me:secret@proxy.corp:3128\nSSL_CERT_FILE=/etc/corp.pem\nNO_PROXY=localhost\n";
        let setup = parse_shell_env(env);
        assert_eq!(setup, ShellSetup { proxy: "http://me:secret@proxy.corp:3128".into(), no_proxy: "localhost".into(), ca_file: "/etc/corp.pem".into() });
        SHELL_ENV_HERE.with(|here| *here.borrow_mut() = Some(env.into()));
        assert_eq!(setup.names(), ["HTTPS_PROXY", "SSL_CERT_FILE"]);
        assert!(parse_shell_env("PATH=/bin\n").is_empty());

        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("projects/forge");
        std::fs::create_dir_all(project.join("repo")).unwrap();
        std::fs::create_dir_all(project.join("work/2-x")).unwrap();
        assert!(use_shell_setup(&project).is_err(), "not a project yet");
        std::fs::write(project.join("project.toml"), "name = \"Forge\"\n").unwrap();
        assert_eq!(shell_setup_for(&project.join("repo")), None);
        assert_eq!(use_shell_setup(&project).unwrap(), setup);
        assert_eq!(shell_setup_for(&project.join("repo")), Some(setup.clone()));
        // Only the choice is written: no proxy, no password, and for you alone.
        let file = crate::git::state_file(SHELL_SETUP_FILE).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("secret") && !text.contains("proxy.corp"), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(file.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert_eq!(shell_setup_for(&project.join("work/2-x")), Some(setup.clone()));
        // A repository's own files never count, wherever it is.
        let inside = project.join("repo/sub");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("project.toml"), "").unwrap();
        std::fs::create_dir_all(inside.join("repo")).unwrap();
        assert_eq!(shell_setup_for(&inside.join("repo")), None);
        forget_shell_setup(&project).unwrap();
        assert_eq!(shell_setup_for(&project.join("repo")), None);
    }

    #[test]
    fn an_older_file_with_the_proxy_in_it_keeps_only_the_choice() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("projects/forge");
        std::fs::create_dir_all(project.join("repo")).unwrap();
        std::fs::write(project.join("project.toml"), "name = \"Forge\"\n").unwrap();
        SHELL_ENV_HERE.with(|here| *here.borrow_mut() = Some("HTTPS_PROXY=http://proxy.corp:3128\n".into()));
        let file = crate::git::state_file(SHELL_SETUP_FILE).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let old = serde_json::json!({ project_key(&project): { "proxy": "http://me:secret@proxy.corp:3128" } });
        std::fs::write(&file, old.to_string()).unwrap();
        // Read once, for a git call: written again with the choice alone, for you only.
        assert_eq!(shell_setup_for(&project.join("repo")).unwrap().proxy, "http://proxy.corp:3128");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("secret"), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // And the same through choosing it again.
        std::fs::write(&file, old.to_string()).unwrap();
        use_shell_setup(&project).unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("secret"));
    }

    #[test]
    fn only_protected_folders_count_as_macos_blocks() {
        let home = Path::new("/Users/me");
        assert_eq!(protected_folder(Path::new("/Users/me/Documents/code/forge"), home), Some("Documents"));
        assert_eq!(protected_folder(Path::new("/Users/me/Library/Mobile Documents/x"), home), Some("iCloud Drive"));
        assert_eq!(protected_folder(Path::new("/Users/me/code/forge"), home), None);
        let eperm = std::io::Error::from_raw_os_error(1);
        let eacces = std::io::Error::from_raw_os_error(13);
        let path = Path::new("/Users/me/Desktop/x");
        assert_eq!(blocked_by(&eperm, path, home), cfg!(target_os = "macos").then_some("Desktop"));
        assert_eq!(blocked_by(&eacces, path, home), None);
    }
}
