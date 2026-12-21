//! The bridge's secret in the macOS Keychain. When the Loomfox app makes the item, its access
//! list trusts that app (by its code signature) alone: another program running as you can't
//! read it without macOS asking you first. (An item some other program made before the app did
//! is read as it is; see docs/BRIDGE.md.)

use std::sync::Mutex;

use crate::store::Keystore;

const SERVICE: &str = "Loomfox bridge";
const ACCOUNT: &str = "phones";
/// `errSecItemNotFound`: the only answer that makes a new secret.
const NOT_FOUND: i32 = -25300;

/// The secret, read once per run: every request checks the paired phones, and asking the
/// Keychain each time could ask you each time. A failure (you said no, a build signed
/// differently) is kept too, until [`Keychain::retry`] (you press Show code again), so a
/// refused read isn't asked again on every redraw.
#[derive(Default)]
pub struct Keychain {
    secret: Mutex<Option<Result<[u8; 32], String>>>,
}

impl Keychain {
    /// Forgets a failed read, so the next one asks the Keychain again.
    pub fn retry(&self) {
        let mut secret = self.secret.lock().unwrap_or_else(|poison| poison.into_inner());
        if secret.as_ref().is_some_and(Result::is_err) {
            *secret = None;
        }
    }
}

impl Keystore for Keychain {
    fn secret(&self) -> Result<[u8; 32], String> {
        let mut secret = self.secret.lock().unwrap_or_else(|poison| poison.into_inner());
        secret
            .get_or_insert_with(|| {
                read_or_make(
                    || security_framework::passwords::get_generic_password(SERVICE, ACCOUNT).map_err(|error| error.code()),
                    |bytes| security_framework::passwords::set_generic_password(SERVICE, ACCOUNT, bytes).map_err(|error| error.code()),
                )
            })
            .clone()
    }

    fn retry(&self) {
        Keychain::retry(self);
    }
}

/// The kept secret, or a new one only when there is none. Any other failure (access refused,
/// cancelled, a build signed differently) is an error: a new secret would make every pairing
/// look forged, and the next write would drop them all.
pub(crate) fn read_or_make(read: impl FnOnce() -> Result<Vec<u8>, i32>, write: impl FnOnce(&[u8]) -> Result<(), i32>) -> Result<[u8; 32], String> {
    match read() {
        Ok(bytes) => bytes.as_slice().try_into().map_err(|_| "The bridge's key in the Keychain isn't one Loomfox made.".to_string()),
        Err(NOT_FOUND) => {
            let mut secret = [0u8; 32];
            getrandom::fill(&mut secret).map_err(|error| error.to_string())?;
            write(&secret).map_err(|code| format!("The Keychain refused the bridge's key ({code})."))?;
            Ok(secret)
        },
        Err(code) => Err(format!("The Keychain didn't give Loomfox the bridge's key ({code}).")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_secret_is_made_only_when_there_is_none() {
        let mut wrote = None;
        let made = read_or_make(|| Err(NOT_FOUND), |bytes| {
            wrote = Some(bytes.to_vec());
            Ok(())
        })
        .unwrap();
        assert_eq!(wrote.as_deref(), Some(&made[..]));
        assert_eq!(read_or_make(|| Ok(vec![5; 32]), |_| panic!("kept secret rewritten")).unwrap(), [5; 32]);
        // Refused, cancelled or signed differently: an error, never a new secret.
        for code in [-128, -25293, -25308, -34018] {
            assert!(read_or_make(|| Err(code), |_| panic!("made a secret after {code}")).is_err());
        }
        assert!(read_or_make(|| Ok(vec![1; 5]), |_| panic!("rewrote")).is_err());
        assert!(read_or_make(|| Err(NOT_FOUND), |_| Err(-25299)).is_err());
    }
}
