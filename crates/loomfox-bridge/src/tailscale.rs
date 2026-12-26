//! How Tailscale stands on this computer, from the `tailscale` command the user installed:
//! `tailscale status --json`, read with a time limit. Loomfox never bundles Tailscale and never
//! changes its settings; it only reads. The idea and the fields follow T3 Code's
//! `packages/tailscale` (MIT, see THIRD_PARTY_NOTICES.md).
//!
//! What it says is untrusted: it decides only whether a code names this computer's tailnet
//! routes ([`crate::listen::routes`]), never which address is listened on or who is let in.

use std::io::Read;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// How long `tailscale status` may take. T3 Code measured 1.8 to 2.6 seconds on Windows.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// The most of its answer read; a tailnet with many machines answers at length.
const MAX_ANSWER: u64 = 8 * 1024 * 1024;

/// Where to download Tailscale, for when it is missing.
pub const DOWNLOAD: &str = "https://tailscale.com/download";

/// How Tailscale stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Tailnet {
    /// No `tailscale` command on this computer.
    Missing,
    /// Installed, and not connected: signed out (`NeedsLogin`), turned off (`Stopped`), or
    /// starting. `backend` is its own word for it.
    Stopped { backend: String },
    /// Connected: this computer's tailnet addresses and its MagicDNS name (without the dot at
    /// the end), when it has one.
    Running { ips: Vec<IpAddr>, name: Option<String> },
    /// It didn't answer in time, or not in a way Loomfox reads.
    Unknown { why: String },
}

impl Tailnet {
    pub fn running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    /// Signed out: it wants you to sign in again.
    pub fn signed_out(&self) -> bool {
        matches!(self, Self::Stopped { backend } if backend == "NeedsLogin" || backend == "NeedsMachineAuth")
    }
}

/// Where to look for the `tailscale` command.
#[derive(Clone, Debug)]
pub struct Finder {
    /// The PATH to search (the login shell's, as agents get it).
    pub path: Option<std::ffi::OsString>,
    /// Places it is installed outside any PATH (the Mac app, Windows' Program Files).
    pub known: Vec<PathBuf>,
}

impl Finder {
    /// The PATH Loomfox gives agents, then where Tailscale's installers put it.
    pub fn system() -> Self {
        let path = loomfox_agents::catalog::login_path().map(Into::into).or_else(|| std::env::var_os("PATH"));
        let known = if cfg!(target_os = "macos") {
            vec![PathBuf::from("/Applications/Tailscale.app/Contents/MacOS/Tailscale"), PathBuf::from("/usr/local/bin/tailscale"), PathBuf::from("/opt/homebrew/bin/tailscale")]
        } else if cfg!(windows) {
            let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
            vec![program_files.join(r"Tailscale\tailscale.exe")]
        } else {
            vec![PathBuf::from("/usr/bin/tailscale"), PathBuf::from("/usr/local/bin/tailscale"), PathBuf::from("/usr/sbin/tailscale")]
        };
        Self { path, known }
    }

    /// The command, if it is anywhere it looks.
    pub fn find(&self) -> Option<PathBuf> {
        let name = if cfg!(windows) { "tailscale.exe" } else { "tailscale" };
        let on_path = self.path.as_ref().into_iter().flat_map(std::env::split_paths).map(|dir| dir.join(name));
        on_path.chain(self.known.iter().cloned()).find(|candidate| is_program(candidate))
    }
}

fn is_program(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// How Tailscale stands now: runs `tailscale status --json` and reads it, within `timeout`.
pub fn status(finder: &Finder, timeout: Duration) -> Tailnet {
    let Some(program) = finder.find() else { return Tailnet::Missing };
    match run(&program, timeout) {
        Ok(answer) => parse(&answer),
        Err(why) => Tailnet::Unknown { why },
    }
}

/// Runs `program status --json` and returns what it printed. What it says on stderr is never
/// kept: it can hold an auth key.
fn run(program: &Path, timeout: Duration) -> Result<Vec<u8>, String> {
    let mut command = Command::new(program);
    command.args(["status", "--json"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window from the phone helper, which has none of its own.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|error| format!("couldn't run tailscale: {error}"))?;
    let stdout = child.stdout.take().ok_or("no output")?;
    // Read on a thread of its own, never waited on past the deadline: a program it started may
    // keep the output open after it is gone.
    let (sent, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.take(MAX_ANSWER).read_to_end(&mut out);
        let _ = sent.send(out);
    });
    let deadline = Instant::now() + timeout;
    let late = || format!("tailscale didn't answer within {:.1} seconds", timeout.as_secs_f32());
    let exit = loop {
        match child.try_wait() {
            Ok(Some(exit)) => break exit,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(late());
            },
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => return Err(error.to_string()),
        }
    };
    let out = read.recv_timeout(deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(200))).map_err(|_| late())?;
    // `tailscale status --json` exits 0 when signed out or stopped too (BackendState says so);
    // anything else is an answer Loomfox doesn't read.
    if !exit.success() {
        return Err(format!("tailscale status failed ({exit})"));
    }
    Ok(out)
}

/// Reads `tailscale status --json`. Anything unexpected reads as [`Tailnet::Unknown`]; addresses
/// outside Tailscale's ranges and names that aren't host names are left out.
pub fn parse(answer: &[u8]) -> Tailnet {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(answer) else {
        return Tailnet::Unknown { why: "tailscale's answer isn't JSON".into() };
    };
    let Some(backend) = value.get("BackendState").and_then(serde_json::Value::as_str) else {
        return Tailnet::Unknown { why: "tailscale didn't say how it stands".into() };
    };
    if backend != "Running" {
        let backend: String = backend.chars().filter(char::is_ascii_alphanumeric).take(32).collect();
        return Tailnet::Stopped { backend };
    }
    let me = value.get("Self");
    let mut ips: Vec<IpAddr> = me
        .and_then(|me| me.get("TailscaleIPs"))
        .and_then(serde_json::Value::as_array)
        .map(|ips| ips.iter().filter_map(serde_json::Value::as_str).filter_map(|ip| ip.parse::<IpAddr>().ok()).filter(|ip| in_tailnet(*ip)).collect())
        .unwrap_or_default();
    ips.dedup();
    let name = me.and_then(|me| me.get("DNSName")).and_then(serde_json::Value::as_str).and_then(dns_name);
    Tailnet::Running { ips, name }
}

/// Tailscale's address ranges: 100.64.0.0/10 and fd7a:115c:a1e0::/48.
pub fn in_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 100 && (64..128).contains(&b)
        },
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

/// A MagicDNS name as a host name: one dot at the end dropped, lower case, letters, digits and
/// hyphens in labels of 1 to 63, at most 253 in all, at least two labels. Anything else: None.
pub fn dns_name(name: &str) -> Option<String> {
    let name = name.trim();
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    let labels: Vec<&str> = name.split('.').collect();
    let good = |label: &&str| !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-') && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    (name.len() <= 253 && labels.len() >= 2 && labels.iter().all(good)).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNNING: &str = r#"{"Version":"1.78.1","BackendState":"Running","Self":{"DNSName":"Studio.tail1234.ts.net.","TailscaleIPs":["100.101.102.103","fd7a:115c:a1e0::1","8.8.8.8","nonsense"]},"Peer":{}}"#;

    #[test]
    fn reads_a_running_tailnet() {
        assert_eq!(
            parse(RUNNING.as_bytes()),
            Tailnet::Running { ips: vec!["100.101.102.103".parse().unwrap(), "fd7a:115c:a1e0::1".parse().unwrap()], name: Some("studio.tail1234.ts.net".into()) }
        );
    }

    #[test]
    fn reads_signed_out_and_stopped() {
        let out = parse(br#"{"BackendState":"NeedsLogin","Self":{"DNSName":"old.tail1234.ts.net.","TailscaleIPs":["100.101.102.103"]}}"#);
        assert_eq!(out, Tailnet::Stopped { backend: "NeedsLogin".into() });
        assert!(out.signed_out() && !out.running());
        let off = parse(br#"{"BackendState":"Stopped"}"#);
        assert!(!off.signed_out() && !off.running());
    }

    #[test]
    fn garbage_is_unknown_never_running() {
        for garbage in [&b""[..], b"not json", b"[]", b"{}", br#"{"BackendState":7}"#, b"\xff\xfe"] {
            assert!(matches!(parse(garbage), Tailnet::Unknown { .. }), "{:?}", String::from_utf8_lossy(garbage));
        }
        // Running, with fields of the wrong kinds: no addresses, no name.
        assert_eq!(parse(br#"{"BackendState":"Running","Self":{"DNSName":5,"TailscaleIPs":"100.101.102.103"}}"#), Tailnet::Running { ips: Vec::new(), name: None });
        // Its own word for a state is kept short and plain.
        assert_eq!(parse(br#"{"BackendState":"Odd\u202eState<script>"}"#), Tailnet::Stopped { backend: "OddStatescript".into() });
    }

    #[test]
    fn names_are_host_names_or_nothing() {
        assert_eq!(dns_name("studio.tail1234.ts.net."), Some("studio.tail1234.ts.net".into()));
        for bad in ["", ".", "studio", "a..b", "-a.b", "a.b-", "a b.c", "a.b/c", "évé.ts.net", &format!("{}.net", "a".repeat(64))] {
            assert_eq!(dns_name(bad), None, "{bad}");
        }
    }

    /// A stand-in `tailscale` (a shell script) on a PATH of its own, with no known places.
    #[cfg(unix)]
    fn stub(script: &str) -> (tempfile::TempDir, Finder) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("tailscale");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let finder = Finder { path: Some(dir.path().as_os_str().to_owned()), known: Vec::new() };
        (dir, finder)
    }

    #[cfg(unix)]
    #[test]
    fn a_stub_tailscale_is_run_and_read() {
        let (_dir, finder) = stub(&format!("[ \"$1 $2\" = 'status --json' ] || exit 9\ncat <<'EOF'\n{RUNNING}\nEOF"));
        assert!(status(&finder, TIMEOUT).running());
        let (_dir, finder) = stub("echo 'garbage {'");
        assert!(matches!(status(&finder, TIMEOUT), Tailnet::Unknown { .. }));
        let (_dir, finder) = stub("echo 'tskey-auth-secret' >&2; exit 1");
        let failed = status(&finder, TIMEOUT);
        assert!(matches!(&failed, Tailnet::Unknown { why } if !why.contains("tskey")), "{failed:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_tailscale_that_hangs_is_cut_off() {
        let (_dir, finder) = stub("sleep 30");
        let started = Instant::now();
        let out = status(&finder, Duration::from_millis(400));
        assert!(matches!(out, Tailnet::Unknown { .. }), "{out:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }

    #[test]
    fn no_tailscale_is_missing() {
        let empty = tempfile::tempdir().unwrap();
        let finder = Finder { path: Some(empty.path().as_os_str().to_owned()), known: vec![empty.path().join("nope")] };
        assert_eq!(status(&finder, TIMEOUT), Tailnet::Missing);
    }
}
