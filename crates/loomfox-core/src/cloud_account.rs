//! Signing in to Loomfox Cloud by email code: the server's wire shapes (field names only), the
//! Cloud address, how a typed code is read, what each refusal means, and how often to read
//! again after errors. Nothing here talks to the network or the Keychain.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Loomfox Cloud's address when `LOOMFOX_CLOUD_URL` isn't set.
pub const DEFAULT_URL: &str = "https://cloud.loomfox.ai";
/// Characters in a sign-in code. Emails show it as two groups of three, like `K7Q-4MZ`.
pub const CODE_LEN: usize = 6;
/// The characters codes are made of: no 0/O or 1/I.
pub const CODE_ALPHABET: &str = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// The most characters of a device name Cloud takes.
pub const DEVICE_NAME_MAX: usize = 100;

/// Loomfox Cloud's address: `LOOMFOX_CLOUD_URL` when set, else [`DEFAULT_URL`]. No trailing `/`.
pub fn cloud_url(set: Option<&str>) -> String {
    set.map(str::trim).filter(|url| !url.is_empty()).unwrap_or(DEFAULT_URL).trim_end_matches('/').to_string()
}

/// A code as typed: case, spaces and hyphens don't matter, and characters codes never use are
/// dropped, so pasting "k7m-2qx" reads as "K7M2QX". At most [`CODE_LEN`] characters.
pub fn normalize_code(raw: &str) -> String {
    raw.chars().map(|c| c.to_ascii_uppercase()).filter(|c| CODE_ALPHABET.contains(*c)).take(CODE_LEN).collect()
}

/// A device name Cloud takes: trimmed, not empty, at most [`DEVICE_NAME_MAX`] characters.
pub fn device_name(name: &str) -> String {
    let name: String = name.trim().chars().take(DEVICE_NAME_MAX).collect();
    if name.trim().is_empty() { "Mac".into() } else { name.trim().to_string() }
}

/// `POST /v1/auth/email/start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailStart {
    pub email: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailStarted {
    /// Seconds until the code stops working.
    pub expires_in: u64,
}

/// `POST /v1/auth/email/verify`. A right code also makes this Mac one of the account's devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailVerify {
    pub email: String,
    pub code: String,
    pub device_name: String,
    pub platform: Option<String>,
}

/// The account a device belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub email: String,
}

/// What a right code returns. The token is shown once; it goes to the Keychain and nowhere else,
/// so this has no `Debug`.
#[derive(Clone, Deserialize)]
pub struct SignedIn {
    pub token: String,
    pub account: Account,
}

/// `GET /v1/me`: whose device this is.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Me {
    pub account: Account,
}

/// Why a sign-in step didn't go through, by the server's error code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInError {
    /// `too_many_codes`: the hourly cap on codes to one address.
    TooManyCodes,
    /// `rate_limited`: too many tries from this network.
    RateLimited,
    /// `invalid_email`.
    InvalidEmail,
    /// `email_unavailable`: this server can't send email.
    EmailUnavailable,
    /// `email_failed`: sending failed this once.
    EmailFailed,
    /// `code_wrong`.
    CodeWrong,
    /// `code_expired`: the code ran out, or was already used.
    CodeExpired,
    /// `code_dead`: too many wrong tries; this code is spent.
    CodeDead,
    /// `unauthorized`: the device's sign-in was taken back.
    SignedOut,
    /// Cloud didn't answer.
    Unreachable,
    /// Any other refusal, with the server's sentence.
    Other(String),
}

impl SignInError {
    /// A refusal by its code; `message` is shown for codes this app doesn't know.
    pub fn from_code(code: &str, message: &str) -> SignInError {
        match code {
            "too_many_codes" => SignInError::TooManyCodes,
            "rate_limited" => SignInError::RateLimited,
            "invalid_email" => SignInError::InvalidEmail,
            "email_unavailable" => SignInError::EmailUnavailable,
            "email_failed" => SignInError::EmailFailed,
            "code_wrong" => SignInError::CodeWrong,
            "code_expired" => SignInError::CodeExpired,
            "code_dead" => SignInError::CodeDead,
            "unauthorized" => SignInError::SignedOut,
            _ => SignInError::Other(message.to_string()),
        }
    }

    /// Whether the code step should offer only a new code (this code can't work any more).
    pub fn needs_new_code(&self) -> bool {
        matches!(self, SignInError::CodeExpired | SignInError::CodeDead)
    }
}

/// How long to wait before reading Cloud again: `every` after a good read, doubling with each
/// error in a row up to `cap`.
pub fn backoff(every: Duration, errors: u32, cap: Duration) -> Duration {
    every.saturating_mul(1u32 << errors.min(16)).min(cap.max(every))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cloud_address_is_the_default_unless_set() {
        assert_eq!(cloud_url(None), "https://cloud.loomfox.ai");
        assert_eq!(cloud_url(Some("  ")), "https://cloud.loomfox.ai");
        assert_eq!(cloud_url(Some("https://staging.example/")), "https://staging.example");
    }

    #[test]
    fn a_pasted_code_reads_however_it_was_typed() {
        assert_eq!(normalize_code("k7m-2qx"), "K7M2QX");
        assert_eq!(normalize_code(" K7M 2QX "), "K7M2QX");
        // 0, O, 1 and I are never in a code; extra characters past six are dropped.
        assert_eq!(normalize_code("o0i1k7m2qxzz"), "K7M2QX");
        assert_eq!(normalize_code("k7"), "K7");
    }

    #[test]
    fn a_device_name_is_never_empty_or_too_long() {
        assert_eq!(device_name("  Studio Mac "), "Studio Mac");
        assert_eq!(device_name("   "), "Mac");
        assert_eq!(device_name(&"x".repeat(150)).len(), DEVICE_NAME_MAX);
    }

    #[test]
    fn every_refusal_code_has_its_meaning() {
        let cases = [
            ("too_many_codes", SignInError::TooManyCodes),
            ("rate_limited", SignInError::RateLimited),
            ("invalid_email", SignInError::InvalidEmail),
            ("email_unavailable", SignInError::EmailUnavailable),
            ("email_failed", SignInError::EmailFailed),
            ("code_wrong", SignInError::CodeWrong),
            ("code_expired", SignInError::CodeExpired),
            ("code_dead", SignInError::CodeDead),
            ("unauthorized", SignInError::SignedOut),
            ("something_new", SignInError::Other("Said so.".into())),
        ];
        for (code, meaning) in cases {
            assert_eq!(SignInError::from_code(code, "Said so."), meaning, "{code}");
        }
        assert!(SignInError::CodeDead.needs_new_code() && SignInError::CodeExpired.needs_new_code());
        assert!(!SignInError::CodeWrong.needs_new_code());
    }

    #[test]
    fn reads_what_the_server_sends() {
        let signed: SignedIn = serde_json::from_str(
            r#"{"token":"lfx_x","device":{"id":"d","name":"Mac","platform":"macos","created_at":"t","last_seen_at":"t","current":true},
                "account":{"id":"a","email":"alex@kitsune.studio","created_at":"t"},"new_account":false}"#,
        )
        .unwrap();
        assert_eq!((signed.token.as_str(), signed.account.email.as_str()), ("lfx_x", "alex@kitsune.studio"));
        let started: EmailStarted = serde_json::from_str(r#"{"ok":true,"expires_in":600}"#).unwrap();
        assert_eq!(started.expires_in, 600);
        let body = serde_json::to_value(EmailVerify { email: "a@b.c".into(), code: "K7M2QX".into(), device_name: "Mac".into(), platform: Some("macos".into()) }).unwrap();
        assert_eq!(body["device_name"], "Mac");
    }

    #[test]
    fn errors_in_a_row_read_less_often_up_to_a_cap() {
        let every = Duration::from_secs(30);
        let cap = Duration::from_secs(300);
        let waits: Vec<u64> = (0..6).map(|errors| backoff(every, errors, cap).as_secs()).collect();
        assert_eq!(waits, [30, 60, 120, 240, 300, 300]);
        assert_eq!(backoff(every, 40, cap), cap);
    }
}
