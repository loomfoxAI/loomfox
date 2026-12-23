//! The agent a Loomfox Cloud computer boots into (`loomfox-machine`, the image's entrypoint).
//!
//! A Cloud computer is one Linux machine per account, made, woken and put to sleep by Cloud.
//! The machine never gets a sign-in from the provider: each time it is woken without one, Cloud
//! hands it a one-time enrollment code (`lfxe_…`), which this agent trades for the machine's own
//! sign-in (`lfx_…`) at `POST /v1/cloud/computer/enroll`. The code arrives one of two ways:
//!
//! - in a file, `/etc/loomfox/enroll_code` (`LOOMFOX_ENROLL_CODE_FILE`), written by the provider
//!   after the machine is up, so it may land a little after boot;
//! - in the machine's settings, `LOOMFOX_ENROLL_CODE`, bound to the machine's own id
//!   (`FLY_MACHINE_ID`, sent as `machine_id`), so a copy of the settings is no use elsewhere.
//!
//! A code works once: the server spends it on any attempt, refused or not, so a refused code
//! is never sent again; the agent waits for a different one. The sign-in is kept in
//! `/data/loomfox/machine/token` (0600, in a 0700 folder), on the disk that survives a stop, and
//! the code file is deleted once used.
//!
//! While a session is at work ([`any_working`]), the agent sends `POST /v1/cloud/computer/heartbeat` every
//! [`Config::heartbeat_every`] with the disk in use. Otherwise it sends nothing at all,
//! so Cloud's quiet-period sleep (and a provider that sleeps a machine with no outbound
//! traffic) can put the computer to sleep. A 401 there means the sign-in was revoked: it is
//! dropped and the agent waits for a new code.
//!
//! Neither the code nor the sign-in is ever logged, put in a command line or passed on to the
//! programs this starts.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// A Cloud sign-in's prefix.
pub const TOKEN_PREFIX: &str = "lfx_";
/// An enrollment code's prefix and length (the prefix and 43 base64url characters).
pub const CODE_PREFIX: &str = "lfxe_";
pub const CODE_LEN: usize = 48;
/// The largest disk a Cloud computer has, in GB: a heartbeat saying more is refused.
pub const MAX_DISK_GB: f64 = 50.0;

/// Where the provider writes the enrollment code by default.
pub const DEFAULT_CODE_FILE: &str = "/etc/loomfox/enroll_code";
/// The persistent disk by default.
pub const DEFAULT_DATA_DIR: &str = "/data";

/// A secret that never shows in `Debug` output or logs.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<hidden>")
    }
}

/// True when `code` has an enrollment code's shape: anything else is never sent.
pub fn code_shaped(code: &str) -> bool {
    code.len() == CODE_LEN
        && code.strip_prefix(CODE_PREFIX).is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

/// What the agent reads from its environment.
#[derive(Clone, Debug)]
pub struct Config {
    /// Cloud's address, without `/v1` (`LOOMFOX_API_URL`).
    pub api_url: String,
    pub code_file: PathBuf,
    pub env_code: Option<Secret>,
    pub machine_id: Option<String>,
    /// The persistent disk (`LOOMFOX_DATA_DIR`, else `/data`).
    pub data: PathBuf,
    /// How long after boot a missing or refused code is looked for again quickly.
    pub enroll_window: Duration,
    /// How often, inside the window.
    pub poll: Duration,
    /// How often, after it.
    pub slow_poll: Duration,
    pub heartbeat_every: Duration,
}

impl Config {
    /// From the environment, read through `var`. Fails without a usable Cloud address.
    pub fn from_env(var: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let var = |name: &str| var(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let secs = |name: &str, default: u64| Duration::from_secs(var(name).and_then(|v| v.parse().ok()).unwrap_or(default));
        let api_url = var("LOOMFOX_API_URL").ok_or("LOOMFOX_API_URL isn't set")?.trim_end_matches('/').to_string();
        check_url(&api_url)?;
        Ok(Self {
            api_url,
            code_file: var("LOOMFOX_ENROLL_CODE_FILE").map(PathBuf::from).unwrap_or_else(|| DEFAULT_CODE_FILE.into()),
            env_code: var("LOOMFOX_ENROLL_CODE").map(Secret::new),
            machine_id: var("FLY_MACHINE_ID"),
            data: var("LOOMFOX_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| DEFAULT_DATA_DIR.into()),
            enroll_window: secs("LOOMFOX_ENROLL_WINDOW_SECS", 300),
            poll: Duration::from_secs(2),
            slow_poll: Duration::from_secs(30),
            heartbeat_every: secs("LOOMFOX_HEARTBEAT_SECS", 30),
        })
    }

    /// The agent's own folder, root's alone: the sign-in lives here.
    pub fn machine_dir(&self) -> PathBuf {
        self.data.join("loomfox/machine")
    }

    pub fn token_file(&self) -> PathBuf {
        self.machine_dir().join("token")
    }

    /// The home folder the session host and the agents run with.
    pub fn home(&self) -> PathBuf {
        self.data.join("home")
    }

    /// The Loomfox folder (`LOOMFOX_ROOT`).
    pub fn root(&self) -> PathBuf {
        self.home().join("loomfox")
    }

    pub fn state_dir(&self) -> PathBuf {
        self.data.join("loomfox/state")
    }

    pub fn host_dir(&self) -> PathBuf {
        self.data.join("loomfox/host")
    }
}

/// HTTPS only, except to this machine itself (tests, a local server).
fn check_url(url: &str) -> Result<(), String> {
    let local = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|base| url.strip_prefix(base).is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/'])));
    if url.starts_with("https://") || local { Ok(()) } else { Err("LOOMFOX_API_URL must be an https:// address".into()) }
}

/// A server's answer: its status and body, or why there was none.
type Reply = Result<(u16, String), String>;

/// What a sign-in check or a heartbeat found.
#[derive(Debug, PartialEq)]
pub enum Beat {
    Ok,
    /// 401: the sign-in is gone (revoked, rotated or deleted).
    SignedOut,
    /// 403: Cloud won't let this computer work right now; the sign-in is kept.
    NotUsable,
    /// No answer, or one this doesn't know: tried again later.
    Failed(String),
}

/// The agent: talks to Cloud and keeps the sign-in.
pub struct Machine {
    pub config: Config,
    http: ureq::Agent,
    log: Box<dyn Fn(&str) + Send + Sync>,
    /// A code file that isn't used is said once, not at every look.
    said_bad_file: AtomicBool,
}

impl Machine {
    /// With `log` taking each line the agent writes (never a secret).
    pub fn new(config: Config, log: impl Fn(&str) + Send + Sync + 'static) -> Self {
        // The process's TLS provider: ring, as the rest of the workspace uses (aws-lc would add a
        // C toolchain to every build). rustls marks it deprecated only for its lack of
        // post-quantum key exchange. Installing twice is harmless (the second is refused).
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(concat!("loomfox-machine/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Self { config, http, log: Box::new(log), said_bad_file: AtomicBool::new(false) }
    }

    fn log(&self, line: &str) {
        (self.log)(line)
    }

    fn url(&self, path: &str) -> String {
        format!("{}/v1/cloud/computer/{path}", self.config.api_url)
    }

    fn call(&self, method: &str, path: &str, token: Option<&Secret>, body: Option<&Value>) -> Reply {
        let url = self.url(path);
        let auth = token.map(|t| format!("Bearer {}", t.expose()));
        let result = match (method, body) {
            ("GET", _) => {
                let mut req = self.http.get(&url);
                if let Some(auth) = &auth {
                    req = req.header("Authorization", auth);
                }
                req.call()
            },
            (_, body) => {
                let mut req = self.http.post(&url).content_type("application/json");
                if let Some(auth) = &auth {
                    req = req.header("Authorization", auth);
                }
                req.send(body.unwrap_or(&json!({})).to_string())
            },
        };
        // Errors name the address at most, never a header or a body.
        let mut response = result.map_err(|error| error.to_string())?;
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().unwrap_or_default();
        Ok((status, text))
    }

    /// The sign-in kept on disk, if any.
    pub fn load_token(&self) -> Option<Secret> {
        let text = std::fs::read_to_string(self.config.token_file()).ok()?;
        let token = text.trim();
        token.starts_with(TOKEN_PREFIX).then(|| Secret::new(token))
    }

    /// Keeps `token`: written to a 0600 file next to it, then renamed over the old one.
    pub fn save_token(&self, token: &Secret) -> io::Result<()> {
        let dir = self.config.machine_dir();
        private_dir(&dir)?;
        let temp = dir.join(".token.new");
        let _ = std::fs::remove_file(&temp);
        let mut file = create_private(&temp)?;
        file.write_all(token.expose().as_bytes())?;
        file.sync_all()?;
        drop(file);
        loomfox_host::private_files::replace(&temp, &self.config.token_file())?;
        loomfox_host::private_files::sync_dir(&dir)
    }

    pub fn drop_token(&self) {
        let _ = std::fs::remove_file(self.config.token_file());
    }

    /// The code in the file, if one is there.
    ///
    /// Only a plain file of this user's that nobody else can read counts: a link, or a file
    /// someone else could have put there or read, is never used.
    fn file_code(&self) -> Option<Secret> {
        let mut text = String::new();
        let mut file = match loomfox_host::private_files::open_private(&self.config.code_file) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                if !self.said_bad_file.swap(true, Ordering::Relaxed) {
                    self.log(&format!("the enrollment code file isn't used: {error}"));
                }
                return None;
            },
        };
        file.read_to_string(&mut text).ok()?;
        Some(Secret::new(text.trim())).filter(|code| !code.expose().is_empty())
    }

    /// Deletes the code file, if it still holds `code` (a newer code written since stays).
    fn remove_code_file(&self, code: &Secret) {
        if self.file_code().as_ref() == Some(code) {
            match std::fs::remove_file(&self.config.code_file) {
                Ok(()) => {},
                Err(error) if error.kind() == io::ErrorKind::NotFound => {},
                Err(error) => self.log(&format!("could not delete the used enrollment code: {}", error.kind())),
            }
        }
    }

    /// Asks Cloud whether `token` still works (`GET /machine`).
    pub fn check(&self, token: &Secret) -> Beat {
        self.beat(self.call("GET", "machine", Some(token), None))
    }

    /// One heartbeat, with the disk in use.
    pub fn heartbeat(&self, token: &Secret, disk_used_gb: Option<f64>) -> Beat {
        let body = match disk_used_gb.and_then(clamp_disk) {
            Some(gb) => json!({ "disk_used_gb": gb }),
            None => json!({}),
        };
        self.beat(self.call("POST", "heartbeat", Some(token), Some(&body)))
    }

    fn beat(&self, reply: Reply) -> Beat {
        match reply {
            Ok((200..=299, _)) => Beat::Ok,
            Ok((401, _)) => Beat::SignedOut,
            Ok((403, _)) => Beat::NotUsable,
            Ok((status, _)) => Beat::Failed(format!("Cloud answered {status}")),
            Err(error) => Beat::Failed(error),
        }
    }

    /// Trades `code` for a sign-in.
    fn enroll(&self, code: &Secret) -> Enroll {
        let mut body = json!({ "code": code.expose() });
        if let Some(id) = &self.config.machine_id {
            body["machine_id"] = json!(id);
        }
        match self.call("POST", "enroll", None, Some(&body)) {
            Ok((200, text)) => {
                let value: Value = serde_json::from_str(&text).unwrap_or_default();
                match value["token"].as_str().filter(|t| t.starts_with(TOKEN_PREFIX)) {
                    Some(token) => Enroll::Token(Secret::new(token), value["computer_id"].as_str().unwrap_or_default().to_string()),
                    None => Enroll::Again("Cloud's answer had no sign-in".into()),
                }
            },
            Ok((401, _)) => Enroll::Refused,
            Ok((429, _)) => Enroll::Again("too many tries".into()),
            Ok((status, _)) => Enroll::Again(format!("Cloud answered {status}")),
            Err(error) => Enroll::Again(error),
        }
    }

    /// Signs the machine in, waiting as long as it takes (until `stop` says to give up):
    ///
    /// 1. A code in the file is always new (a used one is deleted), so it goes first: the
    ///    sign-in on disk may be one Cloud has just revoked.
    /// 2. Else the sign-in on disk, checked once. Only a 401 drops it; with no answer, or a 403,
    ///    it is kept and used.
    /// 3. Else the code in the settings.
    ///
    /// A refused code is never sent again; a different one is waited for, quickly for
    /// [`Config::enroll_window`] after this starts, then every [`Config::slow_poll`].
    pub fn sign_in(&self, stop: &dyn Fn() -> bool) -> Option<Secret> {
        let started = Instant::now();
        let mut spent: Vec<Secret> = Vec::new();
        let mut token_checked = false;
        let mut said_waiting = false;
        let mut said_late = false;
        loop {
            if stop() {
                return None;
            }
            let file = self.file_code().filter(|code| !spent.contains(code));
            if file.is_none() && !token_checked {
                token_checked = true;
                if let Some(token) = self.load_token() {
                    match self.check(&token) {
                        Beat::SignedOut => {
                            self.log("the saved sign-in was revoked; waiting for a new enrollment code");
                            self.drop_token();
                        },
                        Beat::Ok => {
                            self.log("signed in with the saved sign-in");
                            return Some(token);
                        },
                        Beat::NotUsable => {
                            self.log("signed in with the saved sign-in (Cloud says this computer can't work right now)");
                            return Some(token);
                        },
                        Beat::Failed(why) => {
                            self.log(&format!("could not check the saved sign-in ({why}); using it"));
                            return Some(token);
                        },
                    }
                }
            }
            let env = self.config.env_code.clone().filter(|code| !spent.contains(code));
            let from_file = file.is_some();
            if let Some(code) = file.or(env) {
                if !code_shaped(code.expose()) {
                    self.log("the enrollment code isn't one; waiting for another");
                    if from_file {
                        self.remove_code_file(&code);
                    }
                    spent.push(code);
                    continue;
                }
                match self.enroll(&code) {
                    Enroll::Token(token, computer) => {
                        if let Err(error) = self.save_token(&token) {
                            // Not saved: this boot still works; the next one needs a new code.
                            self.log(&format!("could not save the sign-in: {}", error.kind()));
                        }
                        if from_file {
                            self.remove_code_file(&code);
                        }
                        self.log(&format!("enrolled as Cloud computer {computer}"));
                        return Some(token);
                    },
                    Enroll::Refused => {
                        self.log("Cloud refused the enrollment code; waiting for a new one");
                        if from_file {
                            self.remove_code_file(&code);
                        }
                        spent.push(code);
                    },
                    Enroll::Again(why) => self.log(&format!("could not enroll yet ({why}); trying again")),
                }
            } else if !said_waiting {
                said_waiting = true;
                self.log("waiting for an enrollment code");
            }
            let late = started.elapsed() >= self.config.enroll_window;
            if late && !said_late {
                said_late = true;
                self.log("still not signed in; checking for a code less often");
            }
            if !sleep_unless(if late { self.config.slow_poll } else { self.config.poll }, stop) {
                return None;
            }
        }
    }
}

enum Enroll {
    Token(Secret, String),
    /// 401: the code is spent.
    Refused,
    /// Worth trying again with the same code: no answer, too many tries, a server error.
    Again(String),
}

/// Sleeps for `total`, in short steps, returning false as soon as `stop` says so.
pub fn sleep_unless(total: Duration, stop: &dyn Fn() -> bool) -> bool {
    let until = Instant::now() + total;
    while Instant::now() < until {
        if stop() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100).min(until.saturating_duration_since(Instant::now())));
    }
    !stop()
}

/// A disk figure Cloud accepts, or none.
pub fn clamp_disk(gb: f64) -> Option<f64> {
    (gb.is_finite() && gb >= 0.0).then(|| gb.min(MAX_DISK_GB))
}

/// Disk in use on the file system holding `path`, in GB.
#[cfg(unix)]
pub fn disk_used_gb(path: &Path) -> Option<f64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills the zeroed struct for a NUL-terminated path.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let used = (stat.f_blocks as f64 - stat.f_bfree as f64) * stat.f_frsize as f64;
    Some(used / 1e9)
}

#[cfg(not(unix))]
pub fn disk_used_gb(_path: &Path) -> Option<f64> {
    None
}

/// Whether any session in `loomfox --json agent list`'s answer is at work: its agent says it
/// is working, or it is an agent that reports no status (a run without hooks), still running.
/// Waiting on a person, ready, idle, failed or ended doesn't count, nor does a plain shell tab:
/// those leave the computer free to sleep.
pub fn any_working(sessions: &Value) -> bool {
    sessions.as_array().is_some_and(|sessions| {
        sessions.iter().any(|session| match session["status"].as_str() {
            Some("working") => true,
            Some("running") => session["agent"].as_str().is_some_and(|agent| !agent.is_empty()),
            _ => false,
        })
    })
}

/// Makes `dir` (and its parents) with only its owner allowed in.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn create_private(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated() {
        loomfox_testenv::assert_isolated();
    }

    #[test]
    fn code_shape() {
        let good = format!("lfxe_{}", "a".repeat(43));
        assert!(code_shaped(&good));
        assert!(!code_shaped(&good[..47]));
        assert!(!code_shaped(&format!("lfx_{}", "a".repeat(44))));
        assert!(!code_shaped(&format!("lfxe_{}!", "a".repeat(42))));
    }

    #[test]
    fn urls() {
        assert!(check_url("https://cloud.example").is_ok());
        assert!(check_url("http://127.0.0.1:4000").is_ok());
        assert!(check_url("http://localhost").is_ok());
        assert!(check_url("http://cloud.example").is_err());
        assert!(check_url("http://localhost.evil.example").is_err());
    }

    #[test]
    fn disk_is_clamped() {
        assert_eq!(clamp_disk(12.5), Some(12.5));
        assert_eq!(clamp_disk(80.0), Some(MAX_DISK_GB));
        assert_eq!(clamp_disk(-1.0), None);
        assert_eq!(clamp_disk(f64::NAN), None);
        assert_eq!(clamp_disk(f64::INFINITY), None);
    }

    #[test]
    fn what_counts_as_work() {
        let one = |session: Value| any_working(&json!([session]));
        assert!(one(json!({ "status": "working", "agent": "claude" })));
        assert!(one(json!({ "status": "running", "agent": "codex" })));
        assert!(!one(json!({ "status": "running", "agent": null })), "a plain shell");
        for status in ["needs-you", "ready", "idle", "failed", "exited"] {
            assert!(!one(json!({ "status": status, "agent": "claude" })), "{status}");
        }
        assert!(!any_working(&json!([])));
        assert!(!any_working(&json!({ "error": "x" })));
    }
}
