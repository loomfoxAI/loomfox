//! How Tailscale stands on this computer, from the `tailscale` command the user installed:
//! `tailscale status --json`, read with a time limit. Loomfox never bundles Tailscale and never
//! changes its settings; it only reads. The idea and the fields follow T3 Code's
//! `packages/tailscale` (MIT, see THIRD_PARTY_NOTICES.md).
//!
//! What it says is untrusted. It decides whether a code names this computer's tailnet routes
//! ([`crate::listen::routes`]), never which address is listened on. It can only narrow who is let
//! in: a connection on a tailnet address is refused unless the answer names the device there as
//! yours ([`Owners`]), and any doubt refuses it. The handshake still decides who is let in.

use std::collections::HashMap;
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
    /// the end), when it has one; and the login of the Tailscale user it belongs to
    /// ([`login_name`]), unless it carries tags or the login isn't plain.
    Running {
        ips: Vec<IpAddr>,
        name: Option<String>,
        #[serde(default)]
        owner: Option<String>,
    },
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

/// Which tailnet devices are yours: those of this computer's Tailscale user that carry no tags,
/// from the same `tailscale status --json`. Its `Self` and `Peer` entries name each device's
/// `UserID`, `Tags`, `TailscaleIPs`, and for a device shared with you `AltSharerUserID` or
/// `ShareeNode` (Tailscale's `ipnstate.PeerStatus`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owners {
    /// Each tailnet address the answer names, and whether the device there is yours. An address
    /// two devices claim is nobody's.
    by_ip: HashMap<IpAddr, bool>,
}

impl Owners {
    /// Whether the device at `ip` is yours: None when the answer doesn't name it.
    pub fn yours(&self, ip: IpAddr) -> Option<bool> {
        self.by_ip.get(&ip.to_canonical()).copied()
    }
}

/// One answer read both ways.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub tailnet: Tailnet,
    /// None unless Tailscale is running and said who owns what.
    pub owners: Option<Owners>,
}

/// How Tailscale stands now: runs `tailscale status --json` and reads it, within `timeout`.
pub fn status(finder: &Finder, timeout: Duration) -> Tailnet {
    ask(finder, timeout).tailnet
}

/// [`status`], with who owns which tailnet device, from the one answer.
pub fn ask(finder: &Finder, timeout: Duration) -> Answer {
    let Some(program) = finder.find() else { return Answer { tailnet: Tailnet::Missing, owners: None } };
    match run(&program, timeout) {
        Ok(answer) => read(&answer),
        Err(why) => Answer { tailnet: Tailnet::Unknown { why }, owners: None },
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
    read(answer).tailnet
}

/// Reads `tailscale status --json` both ways ([`parse`], [`owners`]).
pub fn read(answer: &[u8]) -> Answer {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(answer) else {
        return Answer { tailnet: Tailnet::Unknown { why: "tailscale's answer isn't JSON".into() }, owners: None };
    };
    let tailnet = parse_value(&value);
    let owners = tailnet.running().then(|| owners(&value));
    Answer { tailnet, owners }
}

fn parse_value(value: &serde_json::Value) -> Tailnet {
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
    // The `User` map is keyed by the decimal user ID; a tagged computer belongs to no person.
    let untagged = me.is_some_and(|me| matches!(me.get("Tags"), None | Some(serde_json::Value::Null)) || me.get("Tags").and_then(serde_json::Value::as_array).is_some_and(Vec::is_empty));
    let owner = me
        .filter(|_| untagged)
        .and_then(|me| me.get("UserID"))
        .and_then(serde_json::Value::as_u64)
        .filter(|id| *id != 0)
        .and_then(|id| value.get("User")?.get(id.to_string())?.get("LoginName")?.as_str().and_then(login_name));
    Tailnet::Running { ips, name, owner }
}

/// A Tailscale login as a policy may name it: `name@domain` (`name@github` too), at most 254
/// characters of letters, digits and `. _ % + -`, one `@` with something on both sides.
/// Anything else: None, so nothing odd ever lands inside the policy's quotes.
pub fn login_name(login: &str) -> Option<String> {
    let login = login.trim();
    let (user, domain) = login.split_once('@')?;
    let plain = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"._%+-".contains(&b));
    (login.len() <= 254 && plain(user) && plain(domain)).then(|| login.to_string())
}

/// Who owns each tailnet device in a running answer. A device is yours when it has the same
/// nonzero `UserID` as this computer, no tags, and wasn't shared in. This computer counts only
/// while it carries no tags itself; a tagged computer belongs to no person, so nothing is.
/// Anything odd (a field of the wrong kind, an address two devices claim) counts as not yours.
pub fn owners(value: &serde_json::Value) -> Owners {
    let user = |node: &serde_json::Value| node.get("UserID").and_then(serde_json::Value::as_u64).filter(|id| *id != 0);
    // `Tags` is left out when there are none; anything but a missing, null or empty list is tags.
    let tagged = |node: &serde_json::Value| match node.get("Tags") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Array(tags)) => !tags.is_empty(),
        Some(_) => true,
    };
    let shared = |node: &serde_json::Value| {
        let sharer = match node.get("AltSharerUserID") {
            None | Some(serde_json::Value::Null) => false,
            Some(id) => id.as_u64() != Some(0),
        };
        let sharee = match node.get("ShareeNode") {
            None | Some(serde_json::Value::Null) => false,
            Some(flag) => flag.as_bool() != Some(false),
        };
        sharer || sharee
    };
    let me = value.get("Self");
    let mine = me.filter(|me| !tagged(me)).and_then(user);
    let mut owners = Owners::default();
    let mut add = |node: &serde_json::Value, yours: bool| {
        let mut ips: Vec<IpAddr> = node
            .get("TailscaleIPs")
            .and_then(serde_json::Value::as_array)
            .map(|ips| ips.iter().filter_map(serde_json::Value::as_str).filter_map(|ip| ip.parse::<IpAddr>().ok()).map(|ip| ip.to_canonical()).filter(|ip| in_tailnet(*ip)).collect())
            .unwrap_or_default();
        ips.sort();
        ips.dedup();
        for ip in ips {
            owners.by_ip.entry(ip).and_modify(|claimed| *claimed = false).or_insert(yours);
        }
    };
    if let Some(me) = me {
        add(me, mine.is_some());
    }
    if let Some(peers) = value.get("Peer").and_then(serde_json::Value::as_object) {
        for peer in peers.values() {
            let yours = mine.is_some() && user(peer) == mine && !tagged(peer) && !shared(peer);
            add(peer, yours);
        }
    }
    owners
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

/// Where you edit your tailnet policy.
pub const POLICY_EDITOR: &str = "https://login.tailscale.com/admin/acls";

/// This computer's names in [`policy`]: its first IPv4 and first IPv6 tailnet address.
fn policy_hosts(ips: &[IpAddr]) -> Vec<(&'static str, IpAddr)> {
    let v4 = ips.iter().copied().find(|ip| ip.is_ipv4() && in_tailnet(*ip));
    let v6 = ips.iter().copied().find(|ip| ip.is_ipv6() && in_tailnet(*ip));
    [("loomfox-computer", v4), ("loomfox-computer-v6", v6)].into_iter().filter_map(|(name, ip)| ip.map(|ip| (name, ip))).collect()
}

fn policy_targets(hosts: &[(&str, IpAddr)], port: u16) -> String {
    hosts.iter().map(|(name, _)| format!("\"{name}:{port}\"")).collect::<Vec<_>>().join(", ")
}

/// The one rule a tailnet policy needs for your phones to reach Loomfox here: from `owner`'s
/// devices (this computer's Tailscale login, already checked by [`login_name`]) to `dst`. A
/// user named in `src` covers only that person's untagged devices. Without a login it falls back
/// to `autogroup:self`, each member's own devices, on `port`: still nobody else's, though it
/// reaches the port on every device of yours, not this computer alone.
fn phone_rule(owner: Option<&str>, dst: &str, port: u16) -> String {
    match owner {
        Some(owner) => format!("{{\"action\": \"accept\", \"src\": [\"{owner}\"], \"dst\": [{dst}]}}"),
        None => format!("{{\"action\": \"accept\", \"src\": [\"autogroup:member\"], \"dst\": [\"autogroup:self:{port}\"]}}"),
    }
}

/// [`phone_rule`] with this computer's addresses written in, for a policy of your own that
/// blocks your phone: the rule to add. None without a tailnet address to name.
pub fn phone_rule_for(ips: &[IpAddr], owner: Option<&str>, port: u16) -> Option<String> {
    let hosts = policy_hosts(ips);
    if hosts.is_empty() {
        return None;
    }
    let owner = owner.and_then(login_name);
    let dst = hosts.iter().map(|(_, ip)| if ip.is_ipv6() { format!("\"[{ip}]:{port}\"") } else { format!("\"{ip}:{port}\"") }).collect::<Vec<_>>().join(", ");
    Some(phone_rule(owner.as_deref(), &dst, port))
}

/// A tailnet policy (HuJSON) in Tailscale's three steps: no allow-all rule (Tailscale has no
/// deny rules, so whatever isn't allowed is blocked); one-way rules only, from `owner`'s own
/// devices (this computer's Tailscale login) to this computer at `ips` on `port` and to servers;
/// and servers tagged `tag:server`, which can be reached and start nothing toward personal
/// devices. Other members of the tailnet get no rule. Its tests check that the owner reaches
/// Loomfox here and that a server can't. Without a plain login the phone rule falls back to
/// `autogroup:self` ([`phone_rule`]) and the server rule is left as a comment to scope by hand.
/// None without a tailnet address to name.
pub fn policy(ips: &[IpAddr], owner: Option<&str>, port: u16) -> Option<String> {
    let hosts = policy_hosts(ips);
    if hosts.is_empty() {
        return None;
    }
    let owner = owner.and_then(login_name);
    let to_port = |port: u16| policy_targets(&hosts, port);
    let servers = match &owner {
        Some(owner) => format!("{{\"action\": \"accept\", \"src\": [\"{owner}\"], \"dst\": [\"tag:server:*\"]}},"),
        None => "// Add one rule per person: {\"action\": \"accept\", \"src\": [\"you@example.com\"], \"dst\": [\"tag:server:*\"]},".to_string(),
    };
    let owner_test = owner.as_ref().map(|owner| format!("    {{\"src\": \"{owner}\", \"accept\": [{}]}},\n", to_port(port))).unwrap_or_default();
    let host_lines: String = hosts.iter().map(|(name, ip)| format!("    \"{name}\": \"{ip}\",\n")).collect();
    Some(format!(
        "// 1. No allow-all rule: Tailscale has no deny rules, so whatever isn't allowed is blocked.\n\
         // 2. One-way rules only: your devices reach this computer on Loomfox's port, and your servers.\n\
         // 3. Servers and cloud machines carry tag:server: they can be reached, and reach none of your devices.\n\
         {{\n\
         \x20 \"hosts\": {{\n\
         {host_lines}\
         \x20 }},\n\
         \x20 \"tagOwners\": {{\n\
         \x20   \"tag:server\": [\"autogroup:admin\"],\n\
         \x20 }},\n\
         \x20 \"acls\": [\n\
         \x20   // Only your own devices reach Loomfox on this computer; other members get nothing here.\n\
         \x20   {phone},\n\
         \x20   // Your devices reach your servers. Servers start nothing toward your devices.\n\
         \x20   {servers}\n\
         \x20 ],\n\
         \x20 \"tests\": [\n\
         {owner_test}\
         \x20   // A server can't reach this computer, on Loomfox's port or any other.\n\
         \x20   {{\"src\": \"tag:server\", \"deny\": [{loomfox}, {ssh}]}},\n\
         \x20 ],\n\
         }}\n",
        phone = phone_rule(owner.as_deref(), &to_port(port), port),
        loomfox = to_port(port),
        ssh = to_port(22),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNNING: &str = r#"{"Version":"1.78.1","BackendState":"Running","Self":{"DNSName":"Studio.tail1234.ts.net.","TailscaleIPs":["100.101.102.103","fd7a:115c:a1e0::1","8.8.8.8","nonsense"]},"Peer":{}}"#;

    #[test]
    fn reads_a_running_tailnet() {
        assert_eq!(
            parse(RUNNING.as_bytes()),
            Tailnet::Running { ips: vec!["100.101.102.103".parse().unwrap(), "fd7a:115c:a1e0::1".parse().unwrap()], name: Some("studio.tail1234.ts.net".into()), owner: None }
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
        assert_eq!(parse(br#"{"BackendState":"Running","Self":{"DNSName":5,"TailscaleIPs":"100.101.102.103"}}"#), Tailnet::Running { ips: Vec::new(), name: None, owner: None });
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

    /// A tailnet as `tailscale status --json` tells it (fields as in Tailscale's
    /// `ipnstate.Status`): this computer, your phone, your laptop, a tagged server, someone
    /// else's phone, a device shared in, one shared out, and one with tags of the wrong kind.
    const TAILNET: &str = r#"{
        "BackendState": "Running",
        "Self": {"DNSName": "studio.tail1234.ts.net.", "UserID": 7001, "TailscaleIPs": ["100.101.102.103", "fd7a:115c:a1e0::1"]},
        "Peer": {
            "nodekey:a": {"DNSName": "pixel.tail1234.ts.net.", "UserID": 7001, "TailscaleIPs": ["100.64.0.2", "fd7a:115c:a1e0::2"]},
            "nodekey:b": {"DNSName": "laptop.tail1234.ts.net.", "UserID": 7001, "Tags": [], "TailscaleIPs": ["100.64.0.3"]},
            "nodekey:c": {"DNSName": "web.tail1234.ts.net.", "UserID": 9999, "Tags": ["tag:server"], "TailscaleIPs": ["100.64.0.4"]},
            "nodekey:d": {"DNSName": "web2.tail1234.ts.net.", "UserID": 7001, "Tags": ["tag:server"], "TailscaleIPs": ["100.64.0.5"]},
            "nodekey:e": {"DNSName": "ana.tail1234.ts.net.", "UserID": 7002, "TailscaleIPs": ["100.64.0.6"]},
            "nodekey:f": {"DNSName": "nas.other.ts.net.", "UserID": 7001, "AltSharerUserID": 8000, "TailscaleIPs": ["100.64.0.7"]},
            "nodekey:g": {"DNSName": "guest.tail1234.ts.net.", "UserID": 7001, "ShareeNode": true, "TailscaleIPs": ["100.64.0.8"]},
            "nodekey:h": {"DNSName": "odd.tail1234.ts.net.", "UserID": 7001, "Tags": "tag:server", "TailscaleIPs": ["100.64.0.9"]},
            "nodekey:i": {"DNSName": "twin.tail1234.ts.net.", "UserID": 7001, "TailscaleIPs": ["100.64.0.2"]}
        }
    }"#;

    fn owners_of(answer: &str) -> Option<Owners> {
        read(answer.as_bytes()).owners
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn only_your_own_untagged_devices_are_yours() {
        let owners = owners_of(TAILNET).unwrap();
        assert_eq!(owners.yours(ip("100.64.0.3")), Some(true), "your laptop, with an empty tag list");
        assert_eq!(owners.yours(ip("fd7a:115c:a1e0::2")), Some(true), "your phone's IPv6 address");
        assert_eq!(owners.yours(ip("::ffff:100.64.0.3")), Some(true), "an IPv4 address mapped into IPv6");
        assert_eq!(owners.yours(ip("100.101.102.103")), Some(true), "this computer");
        for (what, at) in [
            ("a tagged server", "100.64.0.4"),
            ("a server tagged by you", "100.64.0.5"),
            ("another person's phone", "100.64.0.6"),
            ("a device shared in", "100.64.0.7"),
            ("a device of someone you shared with", "100.64.0.8"),
            ("tags of the wrong kind", "100.64.0.9"),
            ("an address two devices claim", "100.64.0.2"),
        ] {
            assert_eq!(owners.yours(ip(at)), Some(false), "{what}");
        }
        assert_eq!(owners.yours(ip("100.64.0.99")), None, "a device it doesn't name");
        assert_eq!(owners.yours(ip("192.168.1.4")), None, "not a tailnet address");
    }

    #[test]
    fn a_tagged_computer_or_an_odd_answer_owns_nothing() {
        let tagged = TAILNET.replacen(r#""UserID": 7001, "TailscaleIPs": ["100.101"#, r#""UserID": 7001, "Tags": ["tag:home"], "TailscaleIPs": ["100.101"#, 1);
        assert_ne!(tagged, TAILNET);
        let owners = owners_of(&tagged).unwrap();
        assert_eq!(owners.yours(ip("100.64.0.3")), Some(false));
        assert_eq!(owners.yours(ip("100.101.102.103")), Some(false));
        for odd in [r#""UserID": 0,"#, r#""UserID": "7001","#, r#""UserID": -7001,"#] {
            let odd = TAILNET.replacen(r#""UserID": 7001,"#, odd, 1);
            assert_eq!(owners_of(&odd).unwrap().yours(ip("100.64.0.3")), Some(false), "{odd}");
        }
        // Peers of the wrong kind: nobody is named, so nobody is let in.
        let owners = owners_of(r#"{"BackendState":"Running","Self":{"UserID":7001,"TailscaleIPs":["100.101.102.103"]},"Peer":[{"UserID":7001,"TailscaleIPs":["100.64.0.3"]}]}"#).unwrap();
        assert_eq!(owners.yours(ip("100.64.0.3")), None);
    }

    #[test]
    fn owners_only_while_running() {
        for answer in [r#"{"BackendState":"Stopped","Self":{"UserID":7001,"TailscaleIPs":["100.101.102.103"]}}"#, r#"{"BackendState":"NeedsLogin"}"#, "not json", "{}"] {
            assert_eq!(owners_of(answer), None, "{answer}");
        }
        assert!(read(TAILNET.as_bytes()).tailnet.running());
    }

    /// The policy with its comments and trailing commas taken out (HuJSON to JSON).
    fn standard(hujson: &str) -> serde_json::Value {
        let lines: Vec<&str> = hujson.lines().map(|line| line.split("//").next().unwrap_or("").trim_end()).filter(|line| !line.is_empty()).collect();
        let json = lines.join("\n").replace(",\n  }", "\n  }").replace(",\n  ]", "\n  ]").replace(",\n}", "\n}");
        serde_json::from_str(&json).unwrap_or_else(|error| panic!("{error}: {json}"))
    }

    #[test]
    fn the_policy_names_this_computer_and_denies_servers() {
        let ips = [ip("fd7a:115c:a1e0::1"), ip("192.168.1.4"), ip("100.101.102.103"), ip("100.64.0.9")];
        let text = policy(&ips, Some("ann@example.com"), 7468).unwrap();
        let value = standard(&text);
        assert_eq!(value["hosts"], serde_json::json!({"loomfox-computer": "100.101.102.103", "loomfox-computer-v6": "fd7a:115c:a1e0::1"}));
        assert_eq!(value["tagOwners"]["tag:server"], serde_json::json!(["autogroup:admin"]));
        let acls = value["acls"].as_array().unwrap();
        assert_eq!(acls[0], serde_json::json!({"action": "accept", "src": ["ann@example.com"], "dst": ["loomfox-computer:7468", "loomfox-computer-v6:7468"]}));
        // Every rule starts at the owner: another member, a group of everyone or a server gets
        // none, and nothing reaches past Loomfox's port on this computer.
        assert!(acls.iter().all(|acl| acl["src"] == serde_json::json!(["ann@example.com"])), "{acls:?}");
        assert!(!text.contains("autogroup:member") && !text.contains("\"*\"") && !text.contains("*:*") && !text.contains("autogroup:self"));
        // Its tests: the owner's phone reaches Loomfox here; a server reaches nothing.
        assert_eq!(
            value["tests"],
            serde_json::json!([
                {"src": "ann@example.com", "accept": ["loomfox-computer:7468", "loomfox-computer-v6:7468"]},
                {"src": "tag:server", "deny": ["loomfox-computer:7468", "loomfox-computer-v6:7468", "loomfox-computer:22", "loomfox-computer-v6:22"]}
            ])
        );
        // Only an IPv4 address: no IPv6 host.
        let v4 = standard(&policy(&[ip("100.101.102.103")], Some("ann@example.com"), 7468).unwrap());
        assert_eq!(v4["acls"][0]["dst"], serde_json::json!(["loomfox-computer:7468"]));
        // No plain login: each member's own devices only, on Loomfox's port, and the server
        // rule is left for the admin to scope.
        for owner in [None, Some("ann\"],\"src\":[\"*@x"), Some("ann@"), Some("@x"), Some("a b@x"), Some("ann@exa\nmple.com")] {
            let text = policy(&ips, owner, 7468).unwrap();
            let value = standard(&text);
            assert_eq!(value["acls"], serde_json::json!([{"action": "accept", "src": ["autogroup:member"], "dst": ["autogroup:self:7468"]}]), "{owner:?}");
            assert_eq!(value["tests"].as_array().unwrap().len(), 1, "{owner:?}");
            assert!(!text.contains("ann"), "{owner:?}");
        }
        // The one rule for a policy that blocks your phone, addresses written in.
        let rule: serde_json::Value = serde_json::from_str(&phone_rule_for(&ips, Some("ann@example.com"), 7468).unwrap()).unwrap();
        assert_eq!(rule, serde_json::json!({"action": "accept", "src": ["ann@example.com"], "dst": ["100.101.102.103:7468", "[fd7a:115c:a1e0::1]:7468"]}));
        // Nothing on the tailnet to name: no policy.
        assert_eq!(phone_rule_for(&[ip("192.168.1.4")], None, 7468), None);
        assert_eq!(policy(&[ip("192.168.1.4")], None, 7468), None);
        assert_eq!(policy(&[], None, 7468), None);
    }

    #[test]
    fn the_owner_is_this_computers_login_when_plain_and_untagged() {
        let owner = |answer: &str| match parse(answer.as_bytes()) {
            Tailnet::Running { owner, .. } => owner,
            other => panic!("{other:?}: {answer}"),
        };
        let with = |login: &str, tags: &str| format!(r#"{{"BackendState":"Running","Self":{{"UserID":7001{tags},"TailscaleIPs":["100.101.102.103"]}},"User":{{"7001":{{"ID":7001,"LoginName":{login}}},"7002":{{"ID":7002,"LoginName":"bo@example.com"}}}}}}"#);
        assert_eq!(owner(&with(r#""ann@example.com""#, "")), Some("ann@example.com".into()));
        assert_eq!(owner(&with(r#""ann@github""#, r#","Tags":[]"#)), Some("ann@github".into()));
        assert_eq!(owner(&with(r#""ann@example.com""#, r#","Tags":["tag:home"]"#)), None, "a tagged computer belongs to no person");
        for odd in [r#""ann""#, r#""ann@ex\"ample.com""#, r#""ann@example.com\n""#, r#""an n@example.com""#, "7", r#""""#] {
            let got = owner(&with(odd, ""));
            assert!(got.is_none() || got.as_deref() == Some("ann@example.com"), "{odd}: {got:?}");
        }
        assert_eq!(owner(&with(r#""ann@ex\"ample.com""#, "")), None);
        assert_eq!(owner(r#"{"BackendState":"Running","Self":{"UserID":7001,"TailscaleIPs":[]}}"#), None, "no User map");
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
        let (_dir, finder) = stub(&format!("[ \"$1 $2\" = 'status --json' ] || exit 9\ncat <<'EOF'\n{TAILNET}\nEOF"));
        assert_eq!(ask(&finder, TIMEOUT).owners.and_then(|owners| owners.yours("100.64.0.3".parse().unwrap())), Some(true));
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
