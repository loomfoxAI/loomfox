//! The pairing code: a random token that lasts ten minutes and works once, shown as a QR code
//! with the Mac's public key and the addresses the phone can reach it at. Codes are made only
//! by the app (Settings › Phones) and kept in its memory, never written anywhere.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use subtle::ConstantTimeEq;

/// The most characters of the computer's name a code carries.
const NAME_CHARS: usize = 64;

/// How long a code works.
pub const LIFETIME: Duration = Duration::from_secs(10 * 60);

/// A code being shown.
pub struct Offer {
    token: [u8; 32],
    expires: Instant,
}

impl std::fmt::Debug for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Offer").field("expires", &self.expires).finish_non_exhaustive()
    }
}

/// Why a token was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No code is shown (none was, it was used, cancelled or replaced).
    NoCode,
    /// The code ran out.
    Expired,
    /// Not the code shown. The code shown stays: it is 32 random bytes, so guessing gets
    /// nowhere, and cancelling it would let anyone on the network stop you pairing.
    Wrong,
}

impl Offer {
    /// A new code, lasting [`LIFETIME`] from `now`.
    pub fn new(now: Instant) -> Result<Self, String> {
        Self::new_for(now, LIFETIME)
    }

    /// A new code lasting `lifetime` from `now`.
    pub fn new_for(now: Instant, lifetime: Duration) -> Result<Self, String> {
        let mut token = [0u8; 32];
        getrandom::fill(&mut token).map_err(|error| format!("No randomness for a pairing code: {error}"))?;
        Ok(Self { token, expires: now + lifetime })
    }

    pub fn expires(&self) -> Instant {
        self.expires
    }

    /// The token as the QR code carries it.
    pub fn token_text(&self) -> String {
        b64url(&self.token)
    }

    /// The text of the QR code: `loomfox://pair?v=1&key=…&token=…&name=…&at=…`. `name` is this
    /// computer's name, which the phone shows ("Paired with MacBook Pro"), even before it can
    /// reach it.
    pub fn uri(&self, mac_public: &[u8; 32], name: &str, addrs: &[SocketAddr]) -> String {
        self.uri_with(mac_public, name, addrs, &[])
    }

    /// [`Offer::uri`] that also names `hosts` (`name:port`, the MagicDNS name), as `&dns=…`
    /// after `at`. A phone from before reads `at` alone, as before.
    pub fn uri_with(&self, mac_public: &[u8; 32], name: &str, addrs: &[SocketAddr], hosts: &[String]) -> String {
        let at = addrs.iter().map(SocketAddr::to_string).collect::<Vec<_>>().join(",");
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(NAME_CHARS).collect();
        let mut uri = format!("loomfox://pair?v=1&key={}&token={}&name={}&at={}", crate::store::hex(mac_public), self.token_text(), percent(&name), percent(&at));
        if !hosts.is_empty() {
            uri.push_str("&dns=");
            uri.push_str(&percent(&hosts.join(",")));
        }
        uri
    }
}

/// Checks `token` (as the phone sent it) against the code in `offer` at `now`, changing
/// nothing: the code is burned only once the phone has proved the connection is live
/// ([`burn`]), so neither a replayed first message nor a wrong guess uses it up.
pub fn check(offer: &Option<Offer>, token: &str, now: Instant) -> Result<(), Refused> {
    let Some(shown) = offer.as_ref() else { return Err(Refused::NoCode) };
    if now >= shown.expires {
        return Err(Refused::Expired);
    }
    let given = unb64url(token).unwrap_or_default();
    if given.len() != 32 || !bool::from(given.as_slice().ct_eq(&shown.token)) {
        return Err(Refused::Wrong);
    }
    Ok(())
}

/// Checks `token` again and, if it is still the code shown, burns it: true when this caller
/// used it. Two phones racing with the same code: only the first gets it.
pub fn burn(offer: &mut Option<Offer>, token: &str, now: Instant) -> bool {
    if check(offer, token, now).is_err() {
        return false;
    }
    *offer = None;
    true
}

/// The QR code for `text`: its width in modules and, row by row, which are dark.
pub fn qr(text: &str) -> Result<(usize, Vec<bool>), String> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).map_err(|error| error.to_string())?;
    let dark = code.to_colors().into_iter().map(|color| color == qrcode::Color::Dark).collect();
    Ok((code.width(), dark))
}

fn b64url(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (ix, byte)| n | (u32::from(*byte) << (16 - 8 * ix)));
        for ix in 0..=chunk.len() {
            out.push(char::from(ABC[(n >> (18 - 6 * ix)) as usize & 63]));
        }
    }
    out
}

fn unb64url(text: &str) -> Option<Vec<u8>> {
    if text.len() > 64 {
        return None;
    }
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::new();
    for chunk in text.as_bytes().chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let mut n = 0u32;
        for (ix, c) in chunk.iter().enumerate() {
            n |= value(*c)? << (18 - 6 * ix);
        }
        for ix in 0..chunk.len() - 1 {
            out.push((n >> (16 - 8 * ix)) as u8);
        }
    }
    Some(out)
}

/// `text` safe in a query value: anything but letters, digits, `.`, `-` and `_` as its UTF-8
/// bytes, `%XX` each.
fn percent(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => char::from(byte).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// This computer's name as its owner knows it ("MacBook Pro"), for the pairing code.
pub fn computer_name() -> String {
    known_computer_name().unwrap_or_else(|| "your computer".into())
}

/// This computer's name as its owner knows it, or None when the system doesn't say.
pub fn known_computer_name() -> Option<String> {
    // Screenshot and phone-fixture runs name a made-up computer: debug builds only, like
    // LOOMFOX_STATE_DIR.
    #[cfg(debug_assertions)]
    if let Some(name) = std::env::var("LOOMFOX_COMPUTER_NAME").ok().filter(|name| !name.trim().is_empty()) {
        return Some(name);
    }
    #[cfg(target_os = "macos")]
    let named = std::process::Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]).output().ok().filter(|out| out.status.success()).map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string());
    #[cfg(windows)]
    let named = std::env::var("COMPUTERNAME").ok();
    #[cfg(not(any(target_os = "macos", windows)))]
    let named = std::fs::read_to_string("/etc/hostname").ok().map(|name| name.trim().to_string());
    named.filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_works_once_and_only_while_it_lasts() {
        let now = Instant::now();
        let offer = Offer::new(now).unwrap();
        let token = offer.token_text();
        assert_eq!(unb64url(&token).unwrap(), offer.token.to_vec());
        let mut shown = Some(offer);
        // Checking (a first message, perhaps replayed) leaves it; burning uses it up.
        assert_eq!(check(&shown, &token, now), Ok(()));
        assert_eq!(check(&shown, &token, now), Ok(()));
        assert!(burn(&mut shown, &token, now));
        assert!(!burn(&mut shown, &token, now));
        assert_eq!(check(&shown, &token, now), Err(Refused::NoCode));

        let mut late = Some(Offer::new(now).unwrap());
        let token = late.as_ref().unwrap().token_text();
        assert_eq!(check(&late, &token, now + LIFETIME), Err(Refused::Expired));
        assert!(!burn(&mut late, &token, now + LIFETIME));
    }

    #[test]
    fn a_wrong_token_is_refused_and_the_code_still_works() {
        let now = Instant::now();
        let mut shown = Some(Offer::new(now).unwrap());
        let right = shown.as_ref().unwrap().token_text();
        assert_eq!(check(&shown, &b64url(&[0u8; 32]), now), Err(Refused::Wrong));
        assert_eq!(check(&shown, "not base64!", now), Err(Refused::Wrong));
        assert!(!burn(&mut shown, &b64url(&[0u8; 32]), now));
        assert!(burn(&mut shown, &right, now));
    }

    #[test]
    fn the_qr_names_the_key_token_and_addresses() {
        let offer = Offer::new(Instant::now()).unwrap();
        let uri = offer.uri(&[1u8; 32], "Mira’s MacBook Pro", &["192.168.1.20:7468".parse().unwrap(), "[fd7a:115c:a1e0::1]:7468".parse().unwrap()]);
        assert!(uri.contains("&name=Mira%E2%80%99s%20MacBook%20Pro&"), "{uri}");
        assert!(uri.starts_with("loomfox://pair?v=1&key=0101"), "{uri}");
        assert!(uri.contains(&format!("&token={}&", offer.token_text())));
        let (width, dark) = qr(&uri).unwrap();
        assert_eq!(dark.len(), width * width);
        assert!(dark[0], "a finder pattern's corner");
        assert!(uri.ends_with("&at=192.168.1.20%3A7468%2C%5Bfd7a%3A115c%3Aa1e0%3A%3A1%5D%3A7468"), "{uri}");
    }

    #[test]
    fn a_magicdns_name_goes_after_the_addresses() {
        let offer = Offer::new(Instant::now()).unwrap();
        let at: Vec<SocketAddr> = vec!["192.168.1.20:7468".parse().unwrap()];
        let plain = offer.uri(&[1u8; 32], "Studio", &at);
        assert!(!plain.contains("dns="), "{plain}");
        let uri = offer.uri_with(&[1u8; 32], "Studio", &at, &["studio.tail1234.ts.net:7468".to_string()]);
        assert!(uri.ends_with("&at=192.168.1.20%3A7468&dns=studio.tail1234.ts.net%3A7468"), "{uri}");
        // Still one QR code a phone can read at the size Settings draws it.
        let (width, _) = qr(&uri).unwrap();
        assert!(width <= 81, "{width}");
    }
}
