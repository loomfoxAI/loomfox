//! Signing this Mac in to Loomfox Cloud: the email-code steps, the device token's one home (the
//! Keychain, behind [`TokenStore`]), and sign-out. A right code also makes this Mac one of the
//! account's devices; there is no separate step for that.
//!
//! What the steps mean is in [`loomfox_core::cloud_account`]. All of this blocks, so it runs off
//! the UI thread.

use std::sync::{Arc, Mutex};

use loomfox_core::cloud_account::{self as ca, Account, EmailStart, EmailStarted, EmailVerify, Me, SignInError, SignedIn};

use crate::cloud_computer::{Curl, Transport, refusal};

/// The Keychain service the device token is saved under. The account is the Cloud address, so a
/// token for one Cloud is never sent to another.
const KEYCHAIN_SERVICE: &str = "Loomfox Cloud";

/// Loomfox Cloud's address for this run.
pub fn cloud_url() -> String {
    ca::cloud_url(std::env::var("LOOMFOX_CLOUD_URL").ok().as_deref())
}

/// Where the device token is kept. It is never written to a file or a log.
pub trait TokenStore: Send + Sync {
    fn get(&self, base: &str) -> Result<Option<String>, String>;
    fn set(&self, base: &str, token: &str) -> Result<(), String>;
    fn delete(&self, base: &str) -> Result<(), String>;
}

/// The macOS Keychain.
pub struct Keychain;

impl TokenStore for Keychain {
    fn get(&self, base: &str) -> Result<Option<String>, String> {
        loomfox_core::platform::secret(KEYCHAIN_SERVICE, base)
    }

    fn set(&self, base: &str, token: &str) -> Result<(), String> {
        loomfox_core::platform::set_secret(KEYCHAIN_SERVICE, base, token)
    }

    fn delete(&self, base: &str) -> Result<(), String> {
        loomfox_core::platform::delete_secret(KEYCHAIN_SERVICE, base)
    }
}

/// Tokens in memory, for tests and screenshot runs.
#[derive(Default)]
pub struct Memory(Mutex<Vec<(String, String)>>);

impl TokenStore for Memory {
    fn get(&self, base: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().map_err(|_| "locked")?.iter().find(|(at, _)| at == base).map(|(_, token)| token.clone()))
    }

    fn set(&self, base: &str, token: &str) -> Result<(), String> {
        let mut saved = self.0.lock().map_err(|_| "locked")?;
        saved.retain(|(at, _)| at != base);
        saved.push((base.to_string(), token.to_string()));
        Ok(())
    }

    fn delete(&self, base: &str) -> Result<(), String> {
        self.0.lock().map_err(|_| "locked")?.retain(|(at, _)| at != base);
        Ok(())
    }
}

/// Whether this run keeps tokens in memory: tests, and screenshot runs that set up a screen.
fn in_memory() -> bool {
    cfg!(test) || (cfg!(feature = "screenshot") && std::env::vars().any(|(name, _)| name.starts_with("LOOMFOX_SCREENSHOT")))
}

/// The token store this run uses.
pub fn token_store() -> Arc<dyn TokenStore> {
    if in_memory() { Arc::new(Memory::default()) } else { Arc::new(Keychain) }
}

/// The sign-in steps against Cloud at `base`.
pub struct Client<T: Transport> {
    pub base: String,
    pub transport: T,
}

/// Loomfox Cloud at `base`, over curl.
pub fn client(base: &str) -> Client<Curl> {
    Client { base: base.to_string(), transport: Curl }
}

impl<T: Transport> Client<T> {
    fn call(&self, method: &str, path: &str, token: &str, body: Option<String>) -> Result<String, SignInError> {
        let url = format!("{}/v1{path}", self.base.trim_end_matches('/'));
        let (status, text) = self.transport.send(method, &url, token, body.as_deref()).map_err(|_| SignInError::Unreachable)?;
        if (200..300).contains(&status) {
            return Ok(text);
        }
        Err(match refusal(status, &text) {
            crate::cloud_computer::SourceError::Refused { code, message } => SignInError::from_code(&code, &message),
            crate::cloud_computer::SourceError::Unreachable(_) => SignInError::Unreachable,
        })
    }

    fn json<V: serde::de::DeserializeOwned>(text: &str) -> Result<V, SignInError> {
        serde_json::from_str(text).map_err(|_| SignInError::Unreachable)
    }

    /// Step 1: email a code to `email`.
    pub fn start(&self, email: &str) -> Result<EmailStarted, SignInError> {
        let body = serde_json::to_string(&EmailStart { email: email.trim().to_string() }).map_err(|_| SignInError::Unreachable)?;
        Self::json(&self.call("POST", "/auth/email/start", "", Some(body))?)
    }

    /// Step 2: the code from the email signs this Mac in, named `device_name`.
    pub fn verify(&self, email: &str, code: &str, device_name: &str) -> Result<SignedIn, SignInError> {
        let request = EmailVerify {
            email: email.trim().to_string(),
            code: ca::normalize_code(code),
            device_name: ca::device_name(device_name),
            platform: Some(std::env::consts::OS.to_string()),
        };
        let body = serde_json::to_string(&request).map_err(|_| SignInError::Unreachable)?;
        Self::json(&self.call("POST", "/auth/email/verify", "", Some(body))?)
    }

    /// Whose device `token` is.
    pub fn me(&self, token: &str) -> Result<Account, SignInError> {
        Self::json::<Me>(&self.call("GET", "/me", token, None)?).map(|me| me.account)
    }

    /// Ends this device's sign-in on Cloud.
    pub fn sign_out(&self, token: &str) -> Result<(), SignInError> {
        self.call("POST", "/auth/sign-out", token, Some("{}".into())).map(|_| ())
    }

    /// Signs this Mac out fully: Cloud ends the device's sign-in, then the token leaves `store`.
    /// The token is the one in `store`, else `held` (the one this run signed in with). It fails,
    /// and changes nothing, unless both are done: a token that can't be read, ended or removed
    /// keeps this Mac signed in so Sign out can be tried again.
    pub fn sign_out_fully(&self, store: &dyn TokenStore, held: Option<&str>) -> Result<(), SignOutFailed> {
        let stored = store.get(&self.base);
        let token = match &stored {
            Ok(Some(token)) => Some(token.as_str()),
            Ok(None) | Err(_) => held,
        };
        match token {
            // A token Cloud already took back (401) is ended too.
            Some(token) => match self.sign_out(token) {
                Ok(()) | Err(SignInError::SignedOut) => {},
                Err(_) => return Err(SignOutFailed),
            },
            // The Keychain couldn't be read and this run holds no token: it may still be there.
            None if stored.is_err() => return Err(SignOutFailed),
            None => {},
        }
        store.delete(&self.base).map_err(|_| SignOutFailed)
    }
}

/// Signing out didn't finish: the token couldn't be read, ended on Cloud, or removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignOutFailed;

#[cfg(test)]
mod tests {
    use super::*;

    struct Canned {
        answers: Mutex<Vec<Result<(u16, String), String>>>,
        asked: Mutex<Vec<(String, String, Option<String>)>>,
    }

    impl Transport for Canned {
        fn send(&self, method: &str, url: &str, token: &str, body: Option<&str>) -> Result<(u16, String), String> {
            self.asked.lock().unwrap().push((format!("{method} {url}"), token.to_string(), body.map(str::to_string)));
            self.answers.lock().unwrap().remove(0)
        }
    }

    fn client(answers: Vec<Result<(u16, String), String>>) -> Client<Canned> {
        Client { base: "https://cloud.example/".into(), transport: Canned { answers: Mutex::new(answers), asked: Mutex::new(Vec::new()) } }
    }

    fn refused(status: u16, code: &str) -> Result<(u16, String), String> {
        Ok((status, format!(r#"{{"error":{{"code":"{code}","message":"Said so."}}}}"#)))
    }

    #[test]
    fn tests_never_use_the_keychain() {
        assert!(in_memory());
        let store = token_store();
        store.set("https://cloud.example", "lfx_a").unwrap();
        assert_eq!(store.get("https://cloud.example").unwrap().as_deref(), Some("lfx_a"));
        // A token is kept per Cloud address.
        assert_eq!(store.get("https://staging.example").unwrap(), None);
        store.delete("https://cloud.example").unwrap();
        assert_eq!(store.get("https://cloud.example").unwrap(), None);
    }

    #[test]
    fn the_code_steps_send_no_token_and_sign_this_mac_in() {
        let steps = client(vec![
            Ok((200, r#"{"ok":true,"expires_in":600}"#.into())),
            Ok((200, r#"{"token":"lfx_new","device":{},"account":{"id":"a","email":"alex@kitsune.studio","created_at":"t"},"new_account":true}"#.into())),
        ]);
        assert_eq!(steps.start(" alex@kitsune.studio ").unwrap().expires_in, 600);
        let signed = steps.verify("alex@kitsune.studio", "k7m-2qx", "  Studio Mac ").ok().unwrap();
        assert_eq!((signed.token.as_str(), signed.account.email.as_str()), ("lfx_new", "alex@kitsune.studio"));
        let asked = steps.transport.asked.lock().unwrap();
        assert_eq!(asked[0].0, "POST https://cloud.example/v1/auth/email/start");
        assert_eq!(asked[0].2.as_deref(), Some(r#"{"email":"alex@kitsune.studio"}"#));
        assert_eq!(asked[1].0, "POST https://cloud.example/v1/auth/email/verify");
        let verify: serde_json::Value = serde_json::from_str(asked[1].2.as_deref().unwrap()).unwrap();
        assert_eq!((verify["code"].as_str(), verify["device_name"].as_str()), (Some("K7M2QX"), Some("Studio Mac")));
        assert!(asked.iter().all(|(_, token, _)| token.is_empty()));
    }

    #[test]
    fn refusals_keep_their_meaning() {
        let steps = client(vec![refused(429, "too_many_codes"), refused(429, "rate_limited"), refused(400, "code_wrong"), refused(400, "code_expired"), Err("offline".into())]);
        assert_eq!(steps.start("a@b.c").err(), Some(SignInError::TooManyCodes));
        assert_eq!(steps.start("a@b.c").err(), Some(SignInError::RateLimited));
        assert_eq!(steps.verify("a@b.c", "K7M2QX", "Mac").err(), Some(SignInError::CodeWrong));
        assert_eq!(steps.verify("a@b.c", "K7M2QX", "Mac").err(), Some(SignInError::CodeExpired));
        assert_eq!(steps.start("a@b.c").err(), Some(SignInError::Unreachable));
    }

    /// A Keychain that fails what it's told to.
    struct Broken {
        get: bool,
        delete: bool,
        inner: Memory,
    }

    impl TokenStore for Broken {
        fn get(&self, base: &str) -> Result<Option<String>, String> {
            if self.get { Err("denied".into()) } else { self.inner.get(base) }
        }

        fn set(&self, base: &str, token: &str) -> Result<(), String> {
            self.inner.set(base, token)
        }

        fn delete(&self, base: &str) -> Result<(), String> {
            if self.delete { Err("denied".into()) } else { self.inner.delete(base) }
        }
    }

    fn broken(get: bool, delete: bool, token: Option<&str>) -> Broken {
        let store = Broken { get, delete, inner: Memory::default() };
        if let Some(token) = token {
            store.inner.set("https://cloud.example/", token).unwrap();
        }
        store
    }

    #[test]
    fn sign_out_ends_the_token_on_cloud_then_removes_it() {
        let ok = || Ok((200, r#"{"ok":true}"#.into()));
        let store = broken(false, false, Some("lfx_saved"));
        let steps = client(vec![ok()]);
        assert_eq!(steps.sign_out_fully(&store, Some("lfx_held")), Ok(()));
        assert_eq!(store.inner.get("https://cloud.example/").unwrap(), None);
        assert_eq!(steps.transport.asked.lock().unwrap()[0].1, "lfx_saved");
        // Already taken back by Cloud: still a full sign-out.
        let store = broken(false, false, Some("lfx_saved"));
        assert_eq!(client(vec![refused(401, "unauthorized")]).sign_out_fully(&store, None), Ok(()));
        // Nothing saved and nothing held: nothing to end.
        let steps = client(vec![]);
        assert_eq!(steps.sign_out_fully(&broken(false, false, None), None), Ok(()));
        assert!(steps.transport.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn sign_out_fails_closed() {
        let ok = || Ok((200, r#"{"ok":true}"#.into()));
        // The Keychain can't be read: the token this run holds is ended instead.
        let store = broken(true, false, Some("lfx_saved"));
        let steps = client(vec![ok()]);
        assert_eq!(steps.sign_out_fully(&store, Some("lfx_held")), Ok(()));
        assert_eq!(steps.transport.asked.lock().unwrap()[0].1, "lfx_held");
        // ...and with no token held, it isn't called signed out.
        let store = broken(true, false, Some("lfx_saved"));
        let steps = client(vec![]);
        assert_eq!(steps.sign_out_fully(&store, None), Err(SignOutFailed));
        assert!(steps.transport.asked.lock().unwrap().is_empty());
        // Cloud can't be reached: the token stays, to try again.
        let store = broken(false, false, Some("lfx_saved"));
        assert_eq!(client(vec![Err("offline".into())]).sign_out_fully(&store, None), Err(SignOutFailed));
        assert_eq!(store.inner.get("https://cloud.example/").unwrap().as_deref(), Some("lfx_saved"));
        // The Keychain won't remove it.
        let store = broken(false, true, Some("lfx_saved"));
        assert_eq!(client(vec![ok()]).sign_out_fully(&store, None), Err(SignOutFailed));
    }

    #[test]
    fn a_taken_back_token_reads_as_signed_out() {
        let steps = client(vec![Ok((200, r#"{"account":{"id":"a","email":"alex@kitsune.studio","created_at":"t"},"device":{},"cloud":{}}"#.into())), refused(401, "unauthorized"), Ok((200, r#"{"ok":true}"#.into()))]);
        assert_eq!(steps.me("lfx_t").unwrap().email, "alex@kitsune.studio");
        assert_eq!(steps.me("lfx_t").err(), Some(SignInError::SignedOut));
        assert_eq!(steps.sign_out("lfx_t"), Ok(()));
        let asked = steps.transport.asked.lock().unwrap();
        assert_eq!((asked[2].0.as_str(), asked[2].1.as_str()), ("POST https://cloud.example/v1/auth/sign-out", "lfx_t"));
    }
}
