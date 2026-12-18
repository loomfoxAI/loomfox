//! The Loomfox Market waitlist, joined from Storefront (and Market mode). Market isn't open, so
//! selling waits behind the waitlist. Joining sends the email you type to the waitlist service
//! (loomfoxAI/waitlist, `POST {base}/api/waitlist`), at [`DEFAULT_URL`] unless [`URL_VAR`] names
//! another address, and only when you press Join. [`URL_VAR`] set but empty keeps the join on this
//! Mac alone. Either way the globe remembers it joined, without the email:
//!
//! ```toml
//! # globes/{account}/waitlist.toml
//! [market]
//! joined = "2026-12-11T04:00:00Z"
//! sent = true                     # the service took the email; false: kept on this Mac only
//! ```

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};

/// Overrides the waitlist service's base address, such as `https://waitlist.example.com`. Set but
/// empty: nothing is sent.
pub const URL_VAR: &str = "LOOMFOX_WAITLIST_URL";

/// The deployed waitlist service, the one the landing site's waitlist form posts to.
pub const DEFAULT_URL: &str = "https://api.loomfox.ai";

/// What the service records as where the signup came from.
pub const SOURCE: &str = "app-storefront";

/// The globe's join, as `waitlist.toml` keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Joined {
    pub joined: String,
    /// The service took the email; false when it was kept on this Mac only.
    #[serde(default)]
    pub sent: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    market: Option<Joined>,
}

pub fn file(globe: &Path) -> PathBuf {
    globe.join("waitlist.toml")
}

/// Whether the globe joined the Market waitlist; a missing or broken file means not yet.
pub fn joined(globe: &Path) -> Option<Joined> {
    toml::from_str::<File>(&crate::read_regular(&file(globe))?).ok()?.market
}

/// Remembers that the globe joined now. `sent`: the service took the email.
pub fn remember(globe: &Path, sent: bool) -> Result<Joined, String> {
    let joined = Joined { joined: crate::time::now(), sent };
    let text = toml::to_string(&File { market: Some(joined.clone()) }).map_err(|error| error.to_string())?;
    crate::write_atomic(&file(globe), text.as_bytes()).map_err(|error| format!("Couldn't save the waitlist: {error}"))?;
    Ok(joined)
}

/// The service's address: [`URL_VAR`]'s when set, [`DEFAULT_URL`] when not, `Ok(None)` when set
/// but empty. Only `https://`, or `http://` to this Mac (for a local service), so the email never
/// goes out unencrypted; any other address is an error, so a mistyped one isn't taken for "no
/// service".
pub fn base_url() -> Result<Option<String>, String> {
    address(std::env::var(URL_VAR).ok().as_deref())
}

fn address(raw: Option<&str>) -> Result<Option<String>, String> {
    let url = raw.unwrap_or(DEFAULT_URL).trim().trim_end_matches('/');
    if url.is_empty() {
        return Ok(None);
    }
    let host = |rest: &str| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        authority.rsplit_once('@').map_or(authority, |(_, host)| host).to_string()
    };
    let ok = match url.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => !host(rest).is_empty(),
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => {
            let host = host(rest);
            let name = match host.strip_prefix('[') {
                Some(v6) => v6.split(']').next().unwrap_or(""),
                None => host.rsplit_once(':').map_or(host.as_str(), |(name, _)| name),
            };
            matches!(name, "localhost" | "127.0.0.1" | "::1")
        }
        _ => false,
    };
    if ok { Ok(Some(url.to_string())) } else { Err(format!("{URL_VAR} must be an https:// address.")) }
}

/// The email, trimmed and lowercased, if it looks like one the service takes.
pub fn email(text: &str) -> Option<String> {
    let email = text.trim().to_lowercase();
    let (user, domain) = email.split_once('@')?;
    let ok = email.len() <= 254
        && !user.is_empty()
        && !user.starts_with('.')
        && !user.ends_with('.')
        && !user.contains("..")
        && domain.contains('.')
        && domain.split('.').all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-'))
        && !email.contains(|c: char| c.is_whitespace() || c == '"' || c == '\\')
        && !domain.contains('@');
    ok.then_some(email)
}

/// The JSON the service takes: the email, the Market mode and where it came from. `website` is
/// the service's honeypot, sent empty.
pub fn body(email: &str) -> serde_json::Value {
    serde_json::json!({ "email": email, "modes": ["market"], "source": SOURCE, "website": "" })
}

/// Sends `email` to the service at `base`, through `curl` (which macOS, Windows and Linux all
/// have). The body goes on curl's standard input, so the email doesn't show in the process list.
pub fn send(base: &str, email: &str) -> Result<(), String> {
    let body = body(email).to_string();
    let config = format!(
        "header = \"Content-Type: application/json\"\ndata-binary = \"{}\"\n",
        body.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let url = format!("{}/api/waitlist", base.trim_end_matches('/'));
    let mut command = crate::platform::command("curl");
    command
        .args(["--silent", "--show-error", "--max-time", "20", "--config", "-", "--request", "POST"])
        .args(["--write-out", "\n%{http_code}", "--", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = crate::platform::spawn_detached(&mut command).map_err(|error| format!("Couldn't run curl: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(config.as_bytes()).map_err(|error| format!("Couldn't run curl: {error}"))?;
    }
    let output = child.wait_with_output().map_err(|error| format!("Couldn't run curl: {error}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let code = text.rsplit_once('\n').map_or(text.as_ref(), |(_, code)| code);
    match code.trim().parse::<u16>().unwrap_or(0) {
        200..=299 => Ok(()),
        422 => Err("Enter a valid email address.".into()),
        429 => Err("Too many tries. Try again in a few minutes.".into()),
        0 => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(if stderr.is_empty() { "Couldn't reach the waitlist.".into() } else { format!("Couldn't reach the waitlist: {stderr}") })
        }
        code => Err(format!("The waitlist answered {code}. Try again later.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn a_globe_remembers_it_joined_without_the_email() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(joined(dir.path()), None);
        let made = remember(dir.path(), false).unwrap();
        assert_eq!(joined(dir.path()), Some(made.clone()));
        assert!(!made.joined.is_empty() && !made.sent);
        let text = std::fs::read_to_string(file(dir.path())).unwrap();
        assert!(text.contains("[market]") && !text.contains('@'), "{text}");
        std::fs::write(file(dir.path()), "market = [").unwrap();
        assert_eq!(joined(dir.path()), None);
    }

    #[test]
    fn only_an_email_is_sent_with_the_market_mode() {
        assert_eq!(email("  Ren@Example.COM ").as_deref(), Some("ren@example.com"));
        for bad in ["", "ren", "ren@", "@example.com", "ren@example", "ren@.com", "ren@example.com.", "r en@example.com", "a@b@example.com", "ren@example..com", ".ren@example.com", "re..n@example.com", "ren@-example.com"] {
            assert_eq!(email(bad), None, "{bad}");
        }
        let body = body("ren@example.com");
        assert_eq!(body, serde_json::json!({ "email": "ren@example.com", "modes": ["market"], "source": "app-storefront", "website": "" }));
    }

    #[test]
    fn the_address_must_be_https_unless_it_is_this_mac() {
        let ok = |raw: &str| address(Some(raw)).unwrap();
        assert_eq!(address(None).unwrap().as_deref(), Some(DEFAULT_URL));
        assert_eq!(ok("  "), None);
        assert_eq!(ok(" https://waitlist.example.com/ ").as_deref(), Some("https://waitlist.example.com"));
        assert_eq!(ok("http://127.0.0.1:8937").as_deref(), Some("http://127.0.0.1:8937"));
        assert_eq!(ok("http://localhost:8080/").as_deref(), Some("http://localhost:8080"));
        assert_eq!(ok("http://localhost/market").as_deref(), Some("http://localhost/market"));
        assert_eq!(ok("http://[::1]:8080").as_deref(), Some("http://[::1]:8080"));
        for bad in ["http://waitlist.example.com", "http://localhost.example.com", "http://localhost@evil.example.com", "ftp://example.com", "waitlist.example.com", "https://"] {
            assert!(address(Some(bad)).is_err(), "{bad}");
        }
    }

    /// A one-request server answering `status`; returns its address and what it was sent.
    fn server(status: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
            let mut seen = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                seen.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&seen).to_string();
                let done = text.split_once("\r\n\r\n").is_some_and(|(head, rest)| {
                    let length = head.lines().find_map(|line| line.to_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap_or(0)));
                    rest.len() >= length.unwrap_or(0)
                });
                if n == 0 || done {
                    break;
                }
            }
            let reply = format!("HTTP/1.1 {status}\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{{\"ok\":true}}");
            stream.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&seen).to_string()
        });
        (address, handle)
    }

    #[test]
    fn join_posts_to_the_service_and_reads_its_answer() {
        let (address, handle) = server("200 OK");
        send(&format!("{address}/"), "ren@example.com").unwrap();
        let request = handle.join().unwrap();
        assert!(request.starts_with("POST /api/waitlist "), "{request}");
        assert!(request.contains(r#""email":"ren@example.com""#) && request.contains(r#""modes":["market"]"#), "{request}");

        let (address, handle) = server("429 Too Many Requests");
        assert_eq!(send(&address, "ren@example.com"), Err("Too many tries. Try again in a few minutes.".into()));
        handle.join().unwrap();
    }
}
