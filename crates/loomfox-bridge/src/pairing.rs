//! The pairing code: a random token that lasts ten minutes and works once, shown as a QR code
//! with the Mac's public key and the addresses the phone can reach it at. Codes are made only
//! by the app (Settings › Phones) and kept in its memory, never written anywhere.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use subtle::ConstantTimeEq;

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
    /// Not the code shown: it is cancelled, so the next try needs a new one.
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

    /// The text of the QR code: `loomfox://pair?v=1&key=…&token=…&at=…`.
    pub fn uri(&self, mac_public: &[u8; 32], addrs: &[SocketAddr]) -> String {
        let at = addrs.iter().map(SocketAddr::to_string).collect::<Vec<_>>().join(",");
        format!("loomfox://pair?v=1&key={}&token={}&at={}", crate::store::hex(mac_public), self.token_text(), percent(&at))
    }
}

/// Checks `token` (as the phone sent it) against the code in `offer` at `now`. A wrong token
/// cancels the code. A right one leaves it in place: it is burned only once the phone has
/// proved the connection is live ([`burn`]), so a replayed first message burns nothing.
pub fn check(offer: &mut Option<Offer>, token: &str, now: Instant) -> Result<(), Refused> {
    let Some(shown) = offer.as_ref() else { return Err(Refused::NoCode) };
    if now >= shown.expires {
        *offer = None;
        return Err(Refused::Expired);
    }
    let given = unb64url(token).unwrap_or_default();
    if given.len() != 32 || !bool::from(given.as_slice().ct_eq(&shown.token)) {
        *offer = None;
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

/// `text` safe in a query value (addresses: digits, dots, colons, brackets, commas).
fn percent(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '.' | '-' | '_' => c.to_string(),
            other => format!("%{:02X}", other as u32),
        })
        .collect()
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
        assert_eq!(check(&mut shown, &token, now), Ok(()));
        assert_eq!(check(&mut shown, &token, now), Ok(()));
        assert!(burn(&mut shown, &token, now));
        assert!(!burn(&mut shown, &token, now));
        assert_eq!(check(&mut shown, &token, now), Err(Refused::NoCode));

        let mut late = Some(Offer::new(now).unwrap());
        let token = late.as_ref().unwrap().token_text();
        assert_eq!(check(&mut late, &token, now + LIFETIME), Err(Refused::Expired));
        assert!(late.is_none());
    }

    #[test]
    fn a_wrong_token_cancels_the_code() {
        let now = Instant::now();
        let mut shown = Some(Offer::new(now).unwrap());
        let right = shown.as_ref().unwrap().token_text();
        assert_eq!(check(&mut shown, &b64url(&[0u8; 32]), now), Err(Refused::Wrong));
        assert_eq!(check(&mut shown, &right, now), Err(Refused::NoCode));
        let mut shown = Some(Offer::new(now).unwrap());
        assert_eq!(check(&mut shown, "not base64!", now), Err(Refused::Wrong));
        assert!(shown.is_none());
    }

    #[test]
    fn the_qr_names_the_key_token_and_addresses() {
        let offer = Offer::new(Instant::now()).unwrap();
        let uri = offer.uri(&[1u8; 32], &["192.168.1.20:7468".parse().unwrap(), "[fd7a:115c:a1e0::1]:7468".parse().unwrap()]);
        assert!(uri.starts_with("loomfox://pair?v=1&key=0101"), "{uri}");
        assert!(uri.contains(&format!("&token={}&", offer.token_text())));
        let (width, dark) = qr(&uri).unwrap();
        assert_eq!(dark.len(), width * width);
        assert!(dark[0], "a finder pattern's corner");
        assert!(uri.ends_with("&at=192.168.1.20%3A7468%2C%5Bfd7a%3A115c%3Aa1e0%3A%3A1%5D%3A7468"), "{uri}");
    }
}
