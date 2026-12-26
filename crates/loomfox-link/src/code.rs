//! The pairing code a phone scans:
//! `loomfox://pair?v=1&key=<hex>&token=<base64url>&name=<computer's name>&at=<addr:port,…>`.

use std::net::SocketAddr;

/// What a pairing code says: the computer's public key (pinned from now on, like `known_hosts`),
/// the one-time token, the computer's name and the addresses it listens on.
#[derive(Clone, PartialEq, Eq)]
pub struct PairCode {
    pub mac_key: [u8; 32],
    pub token: String,
    /// "MacBook Pro"; "your computer" when the code names none.
    pub name: String,
    pub addrs: Vec<SocketAddr>,
    /// MagicDNS routes, `name:port` (`studio.tail1234.ts.net:7468`), tried after `addrs`. Since
    /// revision 6 (`&dns=`); empty in a code from an older computer. A name that isn't a plain
    /// host name is left out.
    pub hosts: Vec<String>,
}

impl std::fmt::Debug for PairCode {
    // The token pairs a phone: never in logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairCode").field("mac_key", &hex(&self.mac_key)).field("name", &self.name).field("addrs", &self.addrs).field("hosts", &self.hosts).finish_non_exhaustive()
    }
}

/// Why a scanned code isn't a Loomfox pairing code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadCode {
    /// Some other QR code (a web address, a Wi-Fi code).
    NotLoomfox,
    /// A Loomfox code from a newer version, which this app can't speak.
    NewerVersion,
    /// A Loomfox code with a part missing or garbled.
    Garbled,
}

impl PairCode {
    pub fn parse(text: &str) -> Result<Self, BadCode> {
        let query = text.trim().strip_prefix("loomfox://pair?").ok_or(BadCode::NotLoomfox)?;
        let get = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='));
        if get("v") != Some("1") {
            return Err(if get("v").is_some() { BadCode::NewerVersion } else { BadCode::Garbled });
        }
        let mac_key = get("key").and_then(unhex32).ok_or(BadCode::Garbled)?;
        let token = get("token").filter(|token| !token.is_empty() && token.len() <= 64 && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).ok_or(BadCode::Garbled)?;
        let at = unpercent(get("at").ok_or(BadCode::Garbled)?).ok_or(BadCode::Garbled)?;
        let addrs = at.split(',').map(str::parse).collect::<Result<Vec<SocketAddr>, _>>().map_err(|_| BadCode::Garbled)?;
        if addrs.is_empty() {
            return Err(BadCode::Garbled);
        }
        let name: String = get("name").and_then(unpercent).unwrap_or_default().chars().filter(|c| !c.is_control()).take(64).collect();
        let name = if name.trim().is_empty() { "your computer".to_string() } else { name.trim().to_string() };
        let hosts = get("dns").and_then(unpercent).map(|dns| dns.split(',').filter_map(host_route).collect()).unwrap_or_default();
        Ok(Self { mac_key, token: token.to_string(), name, addrs, hosts })
    }

    /// Every route the code names, in the order pairing tries them: the addresses, then the
    /// MagicDNS names.
    pub fn routes(&self) -> Vec<crate::route::Route> {
        self.addrs.iter().copied().map(crate::route::Route::Addr).chain(self.hosts.iter().cloned().map(crate::route::Route::Host)).collect()
    }
}

/// `name:port` as a route to try: a host name (letters, digits and hyphens in dot-separated
/// labels, at least two) and a port. Anything else (an address, a path, a user) is None.
pub fn host_route(text: &str) -> Option<String> {
    let (name, port) = text.trim().rsplit_once(':')?;
    let port: u16 = port.parse().ok().filter(|port| *port != 0)?;
    let name = name.to_ascii_lowercase();
    let labels: Vec<&str> = name.split('.').collect();
    let good = |label: &&str| !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-') && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    // A name made of digits alone would be an address.
    let named = labels.iter().any(|label| label.bytes().any(|b| b.is_ascii_lowercase()));
    (name.len() <= 253 && labels.len() >= 2 && labels.iter().all(good) && named).then(|| format!("{name}:{port}"))
}

/// `bytes` as lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 64 hex digits as 32 bytes.
pub fn unhex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (ix, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[ix * 2..ix * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn unpercent(text: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let pair = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&pair).ok()?, 16).ok()?);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_code_the_mac_shows() {
        let key = "01".repeat(32);
        let text = format!("loomfox://pair?v=1&key={key}&token=abc-_9&name=Mira%E2%80%99s%20MacBook%20Pro&at=192.168.1.20%3A7468%2C%5Bfd7a%3A115c%3Aa1e0%3A%3A1%5D%3A7468");
        let code = PairCode::parse(&text).unwrap();
        assert_eq!(code.mac_key, [1u8; 32]);
        assert_eq!(code.token, "abc-_9");
        assert_eq!(code.name, "Mira’s MacBook Pro");
        let unnamed = PairCode::parse(&format!("loomfox://pair?v=1&key={key}&token=a&at=1.2.3.4%3A1")).unwrap();
        assert_eq!(unnamed.name, "your computer");
        assert_eq!(code.addrs, vec!["192.168.1.20:7468".parse().unwrap(), "[fd7a:115c:a1e0::1]:7468".parse().unwrap()]);
        assert!(!format!("{code:?}").contains("abc-_9"), "the token stays out of logs");
    }

    #[test]
    fn reads_magicdns_routes_and_codes_without_them() {
        let key = "01".repeat(32);
        let with = PairCode::parse(&format!("loomfox://pair?v=1&key={key}&token=a&at=192.168.1.20%3A7468&dns=Studio.tail1234.ts.net%3A7468%2Cbad%20name%3A1%2C1.2.3.4%3A5%2Cx.y%3A0")).unwrap();
        assert_eq!(with.addrs, vec!["192.168.1.20:7468".parse().unwrap()]);
        assert_eq!(with.hosts, vec!["studio.tail1234.ts.net:7468".to_string()]);
        let without = PairCode::parse(&format!("loomfox://pair?v=1&key={key}&token=a&at=192.168.1.20%3A7468")).unwrap();
        assert!(without.hosts.is_empty());
        // The `at` list alone is what a phone from before reads: `dns` doesn't change it.
        assert_eq!(with.addrs, without.addrs);
    }

    #[test]
    fn other_codes_are_told_apart() {
        let key = "01".repeat(32);
        assert_eq!(PairCode::parse("https://loomfox.si"), Err(BadCode::NotLoomfox));
        assert_eq!(PairCode::parse(&format!("loomfox://pair?v=2&key={key}&token=a&at=1.2.3.4%3A1")), Err(BadCode::NewerVersion));
        for garbled in [
            format!("loomfox://pair?key={key}&token=a&at=1.2.3.4%3A1"),
            "loomfox://pair?v=1&key=00&token=a&at=1.2.3.4%3A1".to_string(),
            format!("loomfox://pair?v=1&key={key}&token=&at=1.2.3.4%3A1"),
            format!("loomfox://pair?v=1&key={key}&token=a b&at=1.2.3.4%3A1"),
            format!("loomfox://pair?v=1&key={key}&token=a"),
            format!("loomfox://pair?v=1&key={key}&token=a&at=nowhere"),
        ] {
            assert_eq!(PairCode::parse(&garbled), Err(BadCode::Garbled), "{garbled}");
        }
    }
}
