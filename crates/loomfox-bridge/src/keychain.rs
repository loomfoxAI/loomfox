//! The bridge's record in the macOS login Keychain: one generic password (service
//! "Loomfox bridge", account "phones") holding the bridge's secret and the paired phones
//! ([`crate::store`]).
//!
//! This keeps the record out of plain files. It does not keep it from other programs running
//! as you: such a program can read, change or put back an older copy of the item. See the limit
//! in docs/BRIDGE.md, to be closed before the phone app ships by moving to the data-protection
//! keychain locked to the signed app.

use crate::store::{Read, Vault};

const SERVICE: &str = "Loomfox bridge";
const ACCOUNT: &str = "phones";
/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

/// The item in your login Keychain. Only builds signed with a team ID use it ([`signed`]);
/// others keep the record in memory.
#[derive(Default)]
pub struct Keychain;

impl Vault for Keychain {
    fn read(&self) -> Result<Read, String> {
        match security_framework::passwords::get_generic_password(SERVICE, ACCOUNT) {
            Ok(bytes) => Ok(Read::Kept(bytes)),
            Err(error) if error.code() == NOT_FOUND => Ok(Read::Missing),
            Err(error) => Err(format!("The Keychain didn't give Loomfox the paired phones ({}).", error.code())),
        }
    }

    fn write(&self, data: &[u8]) -> Result<(), String> {
        security_framework::passwords::set_generic_password(SERVICE, ACCOUNT, data).map_err(|error| format!("The Keychain refused the paired phones ({}).", error.code()))
    }

    fn reset(&self) -> Result<(), String> {
        match security_framework::passwords::delete_generic_password(SERVICE, ACCOUNT) {
            Err(error) if error.code() != NOT_FOUND => Err(format!("The Keychain refused to remove the paired phones ({}).", error.code())),
            _ => Ok(()),
        }
    }
}

/// Whether this app's signature names a team (a Developer ID or Apple Development certificate;
/// the signature's validity isn't checked here). An unsigned
/// build never uses the Keychain: every rebuild would be a new program to it.
pub fn signed() -> bool {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::string::{CFString, CFStringRef};
    use std::ffi::c_void;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecCodeInfoTeamIdentifier: CFStringRef;
        fn SecCodeCopySelf(flags: u32, code: *mut *mut c_void) -> i32;
        fn SecCodeCopySigningInformation(code: *mut c_void, flags: u32, info: *mut CFDictionaryRef) -> i32;
    }
    const SIGNING_INFORMATION: u32 = 1 << 1;
    // SAFETY: each Create/Copy result is checked for null and wrapped under the create rule,
    // so it is released once; the team value is borrowed from the dictionary (get rule).
    unsafe {
        let mut code: *mut c_void = std::ptr::null_mut();
        if SecCodeCopySelf(0, &mut code) != 0 || code.is_null() {
            return false;
        }
        let _code = CFType::wrap_under_create_rule(code as *const c_void);
        let mut info: CFDictionaryRef = std::ptr::null();
        if SecCodeCopySigningInformation(code, SIGNING_INFORMATION, &mut info) != 0 || info.is_null() {
            return false;
        }
        let info: CFDictionary = CFDictionary::wrap_under_create_rule(info);
        info.find(kSecCodeInfoTeamIdentifier as *const c_void)
            .and_then(|team| CFType::wrap_under_get_rule(*team).downcast::<CFString>())
            .is_some_and(|team| !team.to_string().is_empty())
    }
}
