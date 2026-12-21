//! The bridge's Keychain item on macOS: one generic password holding everything the bridge
//! keeps (the Mac's key and the paired phones, [`crate::store`]). Nothing of it is on disk in a
//! plain file.
//!
//! The item is made by the signed Loomfox app with an access list that trusts that app alone.
//! Before every read the item's access list is checked: anything that lets another program
//! read or change it (any app, a second app) and a partition other than Loomfox's team (the
//! item was made by another program) mean it was tampered with, and pairing is turned off until
//! you remove all phones ([`crate::store::Store::reset`]).
//!
//! This uses the file-based Keychain's access-list calls. Apple marks them deprecated, but
//! they are the only way to see who a generic password trusts.

#![allow(non_upper_case_globals, non_snake_case)]

use std::ffi::{CString, c_char, c_void};
use std::ptr;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeRef, OSStatus, TCFType};
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};

use crate::store::{Read, Vault};

const SERVICE: &str = "Loomfox bridge";
const ACCOUNT: &str = "phones";

const errSecItemNotFound: OSStatus = -25300;
const kSecGenericPasswordItemClass: u32 = u32::from_be_bytes(*b"genp");
const kSecServiceItemAttr: u32 = u32::from_be_bytes(*b"svce");
const kSecAccountItemAttr: u32 = u32::from_be_bytes(*b"acct");
const kSecLabelItemAttr: u32 = u32::from_be_bytes(*b"labl");
const kSecCSSigningInformation: u32 = 1 << 1;

type SecKeychainItemRef = *mut c_void;
type SecAccessRef = *mut c_void;
type SecACLRef = *const c_void;
type SecTrustedApplicationRef = *mut c_void;
type SecKeychainRef = *mut c_void;
type SecCodeRef = *mut c_void;

#[repr(C)]
struct SecKeychainAttribute {
    tag: u32,
    length: u32,
    data: *mut c_void,
}

#[repr(C)]
struct SecKeychainAttributeList {
    count: u32,
    attr: *mut SecKeychainAttribute,
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecACLAuthorizationAny: CFStringRef;
    static kSecACLAuthorizationDecrypt: CFStringRef;
    static kSecACLAuthorizationExportClear: CFStringRef;
    static kSecACLAuthorizationExportWrapped: CFStringRef;
    static kSecACLAuthorizationChangeACL: CFStringRef;
    static kSecACLAuthorizationChangeOwner: CFStringRef;
    static kSecACLAuthorizationPartitionID: CFStringRef;
    static kSecCodeInfoTeamIdentifier: CFStringRef;

    fn SecKeychainFindGenericPassword(
        keychain: CFTypeRef,
        service_len: u32,
        service: *const c_char,
        account_len: u32,
        account: *const c_char,
        password_len: *mut u32,
        password: *mut *mut c_void,
        item: *mut SecKeychainItemRef,
    ) -> OSStatus;
    fn SecKeychainItemCopyContent(item: SecKeychainItemRef, class: *mut u32, attrs: *mut c_void, len: *mut u32, data: *mut *mut c_void) -> OSStatus;
    fn SecKeychainItemFreeContent(attrs: *mut c_void, data: *mut c_void) -> OSStatus;
    fn SecKeychainItemModifyAttributesAndData(item: SecKeychainItemRef, attrs: *const SecKeychainAttributeList, len: u32, data: *const c_void) -> OSStatus;
    fn SecKeychainItemCreateFromContent(
        class: u32,
        attrs: *mut SecKeychainAttributeList,
        len: u32,
        data: *const c_void,
        keychain: SecKeychainRef,
        access: SecAccessRef,
        item: *mut SecKeychainItemRef,
    ) -> OSStatus;
    fn SecKeychainItemDelete(item: SecKeychainItemRef) -> OSStatus;
    fn SecKeychainItemCopyAccess(item: SecKeychainItemRef, access: *mut SecAccessRef) -> OSStatus;
    fn SecAccessCreate(descriptor: CFStringRef, trusted: CFArrayRef, access: *mut SecAccessRef) -> OSStatus;
    fn SecAccessCopyACLList(access: SecAccessRef, list: *mut CFArrayRef) -> OSStatus;
    fn SecACLCopyContents(acl: SecACLRef, apps: *mut CFArrayRef, description: *mut CFStringRef, prompt: *mut u16) -> OSStatus;
    fn SecACLCopyAuthorizations(acl: SecACLRef) -> CFArrayRef;
    fn SecTrustedApplicationCreateFromPath(path: *const c_char, app: *mut SecTrustedApplicationRef) -> OSStatus;
    fn SecTrustedApplicationCopyData(app: SecTrustedApplicationRef, data: *mut CFDataRef) -> OSStatus;
    fn SecCodeCopySelf(flags: u32, code: *mut SecCodeRef) -> OSStatus;
    fn SecCodeCopySigningInformation(code: SecCodeRef, flags: u32, info: *mut CFDictionaryRef) -> OSStatus;
}

fn check(status: OSStatus, what: &str) -> Result<(), String> {
    if status == 0 { Ok(()) } else { Err(format!("The Keychain refused to {what} ({status}).")) }
}

/// A CF object we own, released on drop.
fn owned(ptr: *const c_void) -> Option<CFType> {
    (!ptr.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(ptr) })
}

/// The team that signed this app (its Developer ID), if it is signed with one. An app without
/// one keeps phones in memory only ([`crate::store::MemoryVault`]): it can't be told apart in
/// the Keychain from any other unsigned program.
pub fn team() -> Option<String> {
    unsafe {
        let mut code: SecCodeRef = ptr::null_mut();
        if SecCodeCopySelf(0, &mut code) != 0 {
            return None;
        }
        let _code = owned(code)?;
        let mut info: CFDictionaryRef = ptr::null();
        if SecCodeCopySigningInformation(code, kSecCSSigningInformation, &mut info) != 0 {
            return None;
        }
        let info: CFDictionary = CFDictionary::wrap_under_create_rule(info);
        let team = info.find(kSecCodeInfoTeamIdentifier as *const c_void)?;
        let team = CFType::wrap_under_get_rule(*team).downcast::<CFString>()?.to_string();
        (!team.is_empty()).then_some(team)
    }
}

/// What a trusted application in an access list stands for (its path, as the Keychain keeps it).
fn app_data(app: SecTrustedApplicationRef) -> Option<Vec<u8>> {
    let mut data: CFDataRef = ptr::null();
    if unsafe { SecTrustedApplicationCopyData(app, &mut data) } != 0 || data.is_null() {
        return None;
    }
    Some(unsafe { CFData::wrap_under_create_rule(data) }.bytes().to_vec())
}

/// This app, as an access list names it.
fn this_app() -> Result<(CFType, Vec<u8>), String> {
    let mut app: SecTrustedApplicationRef = ptr::null_mut();
    check(unsafe { SecTrustedApplicationCreateFromPath(ptr::null(), &mut app) }, "name this app")?;
    let owned = owned(app).ok_or("No app.")?;
    let data = app_data(app).ok_or("No app data.")?;
    Ok((owned, data))
}

/// One entry of an item's access list, as read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its authorizations ("decrypt", "change_acl", …; [`AUTHORIZATIONS`] names).
    pub can: Vec<String>,
    /// The programs it trusts: None is any program; each is a trusted app's data.
    pub apps: Option<Vec<Vec<u8>>>,
    /// The partition entry's teams ("teamid:ABCDE12345", "apple-tool:", "cdhash:…").
    pub partitions: Vec<String>,
}

/// The authorizations that let a program read the secret, or change who may.
const GUARDED: [&str; 6] = ["any", "decrypt", "export_clear", "export_wrapped", "change_acl", "change_owner"];

fn authorization_name(text: &str) -> String {
    let known: [(CFStringRef, &str); 7] = unsafe {
        [
            (kSecACLAuthorizationAny, "any"),
            (kSecACLAuthorizationDecrypt, "decrypt"),
            (kSecACLAuthorizationExportClear, "export_clear"),
            (kSecACLAuthorizationExportWrapped, "export_wrapped"),
            (kSecACLAuthorizationChangeACL, "change_acl"),
            (kSecACLAuthorizationChangeOwner, "change_owner"),
            (kSecACLAuthorizationPartitionID, "partition_id"),
        ]
    };
    known
        .iter()
        .find(|(constant, _)| unsafe { CFString::wrap_under_get_rule(*constant) } == text)
        .map_or_else(|| text.to_string(), |(_, name)| (*name).to_string())
}

/// The partition entry's description: a hex-encoded property list `{Partitions: [..]}`.
fn partitions_of(description: &str) -> Vec<String> {
    let bytes: Option<Vec<u8>> = (0..description.len() / 2).map(|ix| u8::from_str_radix(description.get(ix * 2..ix * 2 + 2)?, 16).ok()).collect();
    let text = bytes.and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_else(|| description.to_string());
    let Some(start) = text.find("<array>") else { return Vec::new() };
    let Some(end) = text[start..].find("</array>") else { return Vec::new() };
    text[start..start + end].split("<string>").skip(1).filter_map(|part| part.split("</string>").next()).map(str::to_string).collect()
}

fn entries(item: SecKeychainItemRef) -> Result<Vec<Entry>, String> {
    let mut access: SecAccessRef = ptr::null_mut();
    check(unsafe { SecKeychainItemCopyAccess(item, &mut access) }, "show who can use the bridge's item")?;
    let _access = owned(access).ok_or("No access.")?;
    let mut list: CFArrayRef = ptr::null();
    check(unsafe { SecAccessCopyACLList(access, &mut list) }, "list who can use the bridge's item")?;
    let list: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(list) };
    let mut out = Vec::new();
    for acl in list.iter() {
        let acl = acl.as_CFTypeRef();
        let can: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(SecACLCopyAuthorizations(acl)) };
        let can: Vec<String> = can.iter().filter_map(|each| each.downcast::<CFString>()).map(|each| authorization_name(&each.to_string())).collect();
        let mut apps: CFArrayRef = ptr::null();
        let mut description: CFStringRef = ptr::null();
        let mut prompt = 0u16;
        check(unsafe { SecACLCopyContents(acl, &mut apps, &mut description, &mut prompt) }, "read who can use the bridge's item")?;
        let description = owned(description as *const c_void).and_then(|each| each.downcast::<CFString>()).map(|each| each.to_string()).unwrap_or_default();
        let apps = (!apps.is_null()).then(|| {
            let apps: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(apps) };
            apps.iter().map(|app| app_data(app.as_CFTypeRef() as *mut c_void).unwrap_or_default()).collect()
        });
        let partitions = if can.iter().any(|each| each == "partition_id") { partitions_of(&description) } else { Vec::new() };
        out.push(Entry { can, apps, partitions });
    }
    Ok(out)
}

/// Whether an item with access list `entries` is one only this app (`me`, signed by `team`)
/// made and can use: every entry that lets a program read the secret or change the list trusts
/// this app or no program at all (macOS then asks you), one of them lets this app read it, and
/// the item's partition, when the Keychain keeps one, is this app's team alone. (The login
/// Keychain gives every item the partition of the program that made it: "apple-tool:" for the
/// `security` command, "teamid:…" for a signed app. That is how an item planted trusting only
/// Loomfox is told apart. A Keychain file that keeps no partitions, like the scratch one in the
/// tests, can't tell them apart.)
pub fn trusted(entries: &[Entry], me: &[u8], team: &str) -> bool {
    let guarded: Vec<&Entry> = entries.iter().filter(|entry| entry.can.iter().any(|can| GUARDED.contains(&can.as_str()))).collect();
    let none_but_me = |entry: &&Entry| entry.apps.as_ref().is_some_and(|apps| apps.iter().all(|app| app == me));
    let mine = guarded.iter().any(|entry| entry.can.iter().any(|can| can == "decrypt" || can == "any") && entry.apps.as_ref().is_some_and(|apps| apps.len() == 1));
    let partitions: Vec<&String> = entries.iter().flat_map(|entry| &entry.partitions).collect();
    let team = format!("teamid:{team}");
    let has_partition = entries.iter().any(|entry| entry.can.iter().any(|can| can == "partition_id"));
    mine && guarded.iter().all(none_but_me) && (!has_partition || (partitions.len() == 1 && *partitions[0] == team))
}

/// The bridge's item in the login Keychain (or `keychain`, in tests).
pub struct Keychain {
    team: String,
    keychain: Option<security_framework::os::macos::keychain::SecKeychain>,
}

impl Keychain {
    /// The item in your login Keychain, checked against `team` ([`team`]).
    pub fn new(team: String) -> Self {
        Self { team, keychain: None }
    }

    /// The item in the Keychain file `keychain` (tests: a scratch one, never yours).
    #[doc(hidden)]
    pub fn in_keychain(team: String, keychain: security_framework::os::macos::keychain::SecKeychain) -> Self {
        Self { team, keychain: Some(keychain) }
    }

    fn keychain_ref(&self) -> CFTypeRef {
        self.keychain.as_ref().map_or(ptr::null(), |keychain| keychain.as_CFTypeRef())
    }

    /// The item, if there is one: found without reading its secret (which could ask you).
    fn find(&self) -> Result<Option<CFType>, String> {
        let service = CString::new(SERVICE).map_err(|error| error.to_string())?;
        let account = CString::new(ACCOUNT).map_err(|error| error.to_string())?;
        let mut item: SecKeychainItemRef = ptr::null_mut();
        let status = unsafe {
            SecKeychainFindGenericPassword(
                self.keychain_ref(),
                SERVICE.len() as u32,
                service.as_ptr(),
                ACCOUNT.len() as u32,
                account.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut item,
            )
        };
        if status == errSecItemNotFound {
            return Ok(None);
        }
        check(status, "find the bridge's item")?;
        Ok(owned(item))
    }

    /// The item's access list (tests and diagnostics).
    #[doc(hidden)]
    pub fn entries(&self) -> Result<Option<Vec<Entry>>, String> {
        self.find()?.map(|item| entries(item.as_CFTypeRef() as *mut c_void)).transpose()
    }

    fn is_trusted(&self, item: &CFType) -> Result<bool, String> {
        let (_app, me) = this_app()?;
        Ok(trusted(&entries(item.as_CFTypeRef() as *mut c_void)?, &me, &self.team))
    }
}

impl Vault for Keychain {
    fn read(&self) -> Result<Read, String> {
        let Some(item) = self.find()? else { return Ok(Read::Missing) };
        if !self.is_trusted(&item)? {
            return Ok(Read::Tampered);
        }
        let mut len = 0u32;
        let mut data: *mut c_void = ptr::null_mut();
        check(unsafe { SecKeychainItemCopyContent(item.as_CFTypeRef() as *mut c_void, ptr::null_mut(), ptr::null_mut(), &mut len, &mut data) }, "give Loomfox the bridge's item")?;
        let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, len as usize) }.to_vec();
        unsafe { SecKeychainItemFreeContent(ptr::null_mut(), data) };
        Ok(Read::Kept(bytes))
    }

    fn write(&self, data: &[u8]) -> Result<(), String> {
        if let Some(item) = self.find()? {
            if !self.is_trusted(&item)? {
                return Err(crate::store::TAMPERED.into());
            }
            return check(unsafe { SecKeychainItemModifyAttributesAndData(item.as_CFTypeRef() as *mut c_void, ptr::null(), data.len() as u32, data.as_ptr().cast()) }, "save the paired phones");
        }
        // A new item that trusts this app alone.
        let (app, _) = this_app()?;
        let trusted = CFArray::from_CFTypes(&[app]);
        let mut access: SecAccessRef = ptr::null_mut();
        check(unsafe { SecAccessCreate(CFString::new("Loomfox phone pairing").as_concrete_TypeRef(), trusted.as_concrete_TypeRef(), &mut access) }, "protect the bridge's item")?;
        let _access = owned(access).ok_or("No access.")?;
        let mut service = SERVICE.as_bytes().to_vec();
        let mut account = ACCOUNT.as_bytes().to_vec();
        let mut label = SERVICE.as_bytes().to_vec();
        let mut attrs = [
            SecKeychainAttribute { tag: kSecServiceItemAttr, length: service.len() as u32, data: service.as_mut_ptr().cast() },
            SecKeychainAttribute { tag: kSecAccountItemAttr, length: account.len() as u32, data: account.as_mut_ptr().cast() },
            SecKeychainAttribute { tag: kSecLabelItemAttr, length: label.len() as u32, data: label.as_mut_ptr().cast() },
        ];
        let mut list = SecKeychainAttributeList { count: attrs.len() as u32, attr: attrs.as_mut_ptr() };
        let mut item: SecKeychainItemRef = ptr::null_mut();
        check(
            unsafe { SecKeychainItemCreateFromContent(kSecGenericPasswordItemClass, &mut list, data.len() as u32, data.as_ptr().cast(), self.keychain_ref() as SecKeychainRef, access, &mut item) },
            "keep the paired phones",
        )?;
        drop(owned(item));
        Ok(())
    }

    fn reset(&self) -> Result<(), String> {
        match self.find()? {
            Some(item) => check(unsafe { SecKeychainItemDelete(item.as_CFTypeRef() as *mut c_void) }, "remove the bridge's item"),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(can: &[&str], apps: Option<&[&[u8]]>, partitions: &[&str]) -> Entry {
        Entry {
            can: can.iter().map(|each| (*each).to_string()).collect(),
            apps: apps.map(|apps| apps.iter().map(|app| app.to_vec()).collect()),
            partitions: partitions.iter().map(|each| (*each).to_string()).collect(),
        }
    }

    const ME: &[u8] = b"/Applications/Loomfox.app";

    fn made_by_loomfox() -> Vec<Entry> {
        vec![
            entry(&["encrypt"], None, &[]),
            entry(&["decrypt", "derive", "export_clear", "export_wrapped", "mac", "sign"], Some(&[ME]), &[]),
            entry(&["change_acl"], Some(&[]), &[]),
            entry(&["partition_id"], None, &["teamid:ABCDE12345"]),
        ]
    }

    #[test]
    fn only_an_item_loomfox_made_for_itself_is_trusted() {
        assert!(trusted(&made_by_loomfox(), ME, "ABCDE12345"));
        // Made by `security add-generic-password -A`: any app may read it.
        let mut any = made_by_loomfox();
        any[1].apps = None;
        assert!(!trusted(&any, ME, "ABCDE12345"));
        // Trusts a second program too.
        let mut two = made_by_loomfox();
        two[1].apps = Some(vec![ME.to_vec(), b"/usr/bin/security".to_vec()]);
        assert!(!trusted(&two, ME, "ABCDE12345"));
        // Trusts only some other program.
        let mut other = made_by_loomfox();
        other[2].apps = Some(vec![b"/tmp/agent".to_vec()]);
        assert!(!trusted(&other, ME, "ABCDE12345"));
        // Lets anyone change who may read it.
        let mut anyone = made_by_loomfox();
        anyone[2].apps = None;
        assert!(!trusted(&anyone, ME, "ABCDE12345"));
        // Trusts nobody to read it, not even Loomfox.
        let mut nobody = made_by_loomfox();
        nobody[1].apps = Some(Vec::new());
        assert!(!trusted(&nobody, ME, "ABCDE12345"));
        // Made by another program (its partition), even trusting only Loomfox.
        for partitions in [vec!["apple-tool:"], vec!["cdhash:0011"], vec!["teamid:ABCDE12345", "apple-tool:"], vec![], vec!["teamid:ZZZZZ99999"]] {
            // An empty partition entry counts as made by someone else too.
            let mut made = made_by_loomfox();
            made[3].partitions = partitions.iter().map(|each| (*each).to_string()).collect();
            assert!(!trusted(&made, ME, "ABCDE12345"), "{partitions:?}");
        }
        // A Keychain that keeps no partition: the access list alone decides.
        let mut unpartitioned = made_by_loomfox();
        unpartitioned.pop();
        assert!(trusted(&unpartitioned, ME, "ABCDE12345"));
        // No entry guarding the secret at all.
        assert!(!trusted(&[entry(&["partition_id"], None, &["teamid:ABCDE12345"])], ME, "ABCDE12345"));
    }

    /// Against a real Keychain file: a scratch one made for this test and deleted after, never
    /// yours. Ignored by default because creating a Keychain file can touch the search list;
    /// run with `cargo test -p loomfox-bridge -- --ignored real_keychain`.
    #[test]
    #[ignore]
    fn real_keychain_items_read_as_expected() {
        use security_framework::os::macos::keychain::CreateOptions;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("scratch.keychain-db");
        let keychain = CreateOptions::new().password("scratch").prompt_user(false).create(&path).unwrap();
        let vault = Keychain::in_keychain("NOTEAM".into(), keychain.clone());
        assert_eq!(vault.read().unwrap(), Read::Missing);
        vault.write(b"{}").unwrap();
        let (_app, me) = this_app().unwrap();
        let made = vault.entries().unwrap().unwrap();
        let shown = |entries: &[Entry]| entries.iter().map(|entry| format!("{:?} {:?} {:?}", entry.can, entry.apps.as_ref().map(|apps| apps.iter().map(|app| String::from_utf8_lossy(app).into_owned()).collect::<Vec<_>>()), entry.partitions)).collect::<Vec<_>>().join("\n");
        eprintln!("made by this test:\n{}", shown(&made));
        // Every entry that guards the secret trusts this program alone.
        let guarded: Vec<&Entry> = made.iter().filter(|entry| entry.can.iter().any(|can| GUARDED.contains(&can.as_str()))).collect();
        assert!(!guarded.is_empty());
        assert!(guarded.iter().all(|entry| entry.apps.as_ref().is_some_and(|apps| apps.iter().all(|app| *app == me))), "{}", shown(&made));
        // This scratch Keychain keeps no partition, so the access list decides: it is ours.
        assert!(trusted(&made, &me, "NOTEAM"));
        assert_eq!(vault.read().unwrap(), Read::Kept(b"{}".to_vec()));
        vault.write(b"{\"v\":1}").unwrap();
        assert_eq!(vault.read().unwrap(), Read::Kept(b"{\"v\":1}".to_vec()));
        vault.reset().unwrap();
        assert_eq!(vault.read().unwrap(), Read::Missing);
        // Planted by `security add-generic-password -A`: any app may read it.
        let status = std::process::Command::new("/usr/bin/security")
            .args(["add-generic-password", "-A", "-s", SERVICE, "-a", ACCOUNT, "-w", "planted"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let planted = vault.entries().unwrap().unwrap();
        eprintln!("planted:\n{}", shown(&planted));
        assert!(!trusted(&planted, &me, "NOTEAM"));
        assert_eq!(vault.read().unwrap(), Read::Tampered);
        assert!(vault.write(b"{}").is_err());
        vault.reset().unwrap();
        assert_eq!(vault.read().unwrap(), Read::Missing);
        let _ = std::process::Command::new("/usr/bin/security").arg("delete-keychain").arg(&path).status();
    }

    #[test]
    fn the_partition_list_is_read_from_its_hex_plist() {
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>Partitions</key><array><string>teamid:ABCDE12345</string><string>apple-tool:</string></array></dict></plist>"#;
        let hex: String = plist.bytes().map(|byte| format!("{byte:02X}")).collect();
        assert_eq!(partitions_of(&hex), vec!["teamid:ABCDE12345", "apple-tool:"]);
        assert!(partitions_of("zz").is_empty());
    }
}
