//! Windows: an AF_UNIX socket (`uds_windows`) in a folder this user owns and whose access list
//! names only this user, and the peer's token (from `SIO_AF_UNIX_GETPEERPID`) checked against
//! ours: the same user, at our integrity level or above, and not sandboxed.

use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, AsRawSocket};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE, LocalFree};
use windows_sys::Win32::Networking::WinSock::{SIO_AF_UNIX_GETPEERPID, SOCKET, WSAIoctl};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetLengthSid, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsTokenRestricted, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TOKEN_USER, TokenIntegrityLevel, TokenIsAppContainer, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, GetCurrentProcess, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

pub use uds_windows::{UnixListener as Listener, UnixStream as Stream};

fn not_ours(dir: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not our folder", dir.display()))
}

/// Makes `dir` if needed, makes this user its owner and gives it an access list naming only
/// this user (not inherited from above), the equivalent of 0700. A link, a file, or a folder we
/// may not take over (another user's, made for us on a shared path) is refused.
pub fn prepare_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(not_ours(dir));
    }
    restrict_to_user(dir).map_err(|_| not_ours(dir))
}

/// SYSTEM and the Administrators group, which OpenSSH for Windows also lets a private key's
/// access list name.
const ALSO_ADMITTED: [&str; 2] = ["S-1-5-18", "S-1-5-32-544"];

/// A link (or any other reparse point) in the path's place is opened itself, never followed;
/// [`is_plain`] and [`only_this_user`] then refuse it.
pub fn no_follow(options: &mut OpenOptions) {
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
}

/// `path`, a file or a folder, opened without following a link.
pub fn open_any(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).open(path)
}

fn is_reparse_point(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

pub fn is_plain(file: &File) -> io::Result<bool> {
    let meta = file.metadata()?;
    Ok(meta.is_file() && !is_reparse_point(&meta))
}

/// Flushing a folder needs it opened for writing.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    OpenOptions::new().read(true).write(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).open(dir)?.sync_all()
}

/// Written through to the disk. That call can refuse a target someone has open, which a reader
/// of the phone list may, so then the plain rename, which can replace one, does it.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let (old, new) = (wide(from), wide(to));
    // SAFETY: both names are NUL-terminated and live through the call.
    if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) } != 0 {
        return Ok(());
    }
    fs::rename(from, to)
}

/// What tells one file from another: its volume and its 128-bit file id.
pub fn identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    // SAFETY: a plain struct of numbers, for which all zeroes is a value.
    let mut id: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for the call, and `id` is sized for the class asked.
    let ok = unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileIdInfo, (&mut id as *mut FILE_ID_INFO).cast(), size_of::<FILE_ID_INFO>() as u32) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((id.VolumeSerialNumber, id.FileId.Identifier))
}

pub fn owned(file: &File) -> io::Result<bool> {
    admits_only_us(file, false)
}

pub fn only_this_user(file: &File) -> io::Result<bool> {
    admits_only_us(file, true)
}

/// Whether `file` is ours, and with `list` also whether its access list lets in nobody else.
fn admits_only_us(file: &File, list: bool) -> io::Result<bool> {
    use windows_sys::Win32::Security::Authorization::GetSecurityInfo;
    use windows_sys::Win32::Security::{ACCESS_ALLOWED_ACE, ACE_HEADER, ACL_SIZE_INFORMATION, AclSizeInformation, GetAce, GetAclInformation};
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;
    if is_reparse_point(&file.metadata()?) {
        return Ok(false);
    }
    let user = current_user_string().ok_or_else(io::Error::last_os_error)?;
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let mut owner: PSID = ptr::null_mut();
    let mut dacl: *mut ACL = ptr::null_mut();
    // SAFETY: the handle is open for the call (opened to read, so its security can be read);
    // `owner` and `dacl` point into `descriptor`, which is freed with LocalFree below.
    let error = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if error != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let checked = (|| {
        // The owner may be you, SYSTEM or Administrators, as OpenSSH for Windows allows: a
        // file made by an elevated process is owned by Administrators.
        // SAFETY: `owner` is a valid SID inside `descriptor` (checked non-null).
        let owner = if owner.is_null() { None } else { unsafe { sid_string(owner) } };
        if !owner.as_deref().is_some_and(|owner| owner == user || ALSO_ADMITTED.contains(&owner)) {
            return false;
        }
        if !list {
            return true;
        }
        // A missing access list lets everyone in.
        if dacl.is_null() {
            return false;
        }
        let mut size: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `dacl` is the access list read above; `size` is sized for the class asked.
        let ok = unsafe { GetAclInformation(dacl, (&mut size as *mut ACL_SIZE_INFORMATION).cast(), size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation) };
        if ok == 0 {
            return false;
        }
        (0..size.AceCount).all(|index| {
            let mut ace: *mut c_void = ptr::null_mut();
            // SAFETY: `index` is below the list's entry count.
            if unsafe { GetAce(dacl, index, &mut ace) } == 0 || ace.is_null() {
                return false;
            }
            // SAFETY: every entry starts with an ACE_HEADER.
            let header = unsafe { &*ace.cast::<ACE_HEADER>() };
            match header.AceType {
                // Taking access away from anyone is fine.
                ACCESS_DENIED_ACE_TYPE => true,
                ACCESS_ALLOWED_ACE_TYPE => {
                    // SAFETY: an allowed entry is an ACCESS_ALLOWED_ACE whose SID starts at SidStart.
                    let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
                    let sid = (&allowed.SidStart as *const u32).cast_mut().cast::<c_void>();
                    // SAFETY: `sid` points at the entry's SID.
                    let sid = unsafe { sid_string(sid) };
                    sid.as_deref().is_some_and(|sid| sid == user || ALSO_ADMITTED.contains(&sid))
                },
                // Any other kind of entry (object, callback, audit) isn't understood: refused.
                _ => false,
            }
        })
    })();
    // SAFETY: made by GetSecurityInfo above.
    unsafe { LocalFree(descriptor) };
    Ok(checked)
}

/// A SID as text (`S-1-5-…`).
///
/// # Safety
/// `sid` must point at a valid SID.
unsafe fn sid_string(sid: PSID) -> Option<String> {
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: the caller passes a valid SID; the text is freed with LocalFree below.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return None;
    }
    let out = unsafe { wide_to_string(text) };
    unsafe { LocalFree(text.cast()) };
    Some(out)
}

pub fn try_lock(lock: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(lock)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

/// The folder admits only this user, and a new socket inherits that; a socket left by a host
/// that crashed is removed first. `publish` runs before binding, so host.pid is there by then.
pub fn listen(socket: &Path, publish: impl FnOnce() -> io::Result<()>) -> io::Result<Listener> {
    publish()?;
    let _ = fs::remove_file(socket);
    Listener::bind(socket)
}

/// Whether the peer may drive this host: see [`admits`].
pub fn same_user(stream: &Stream) -> bool {
    let (Some(ours), Some(peer)) = (current_token(), peer_pid(stream).and_then(process_token)) else { return false };
    admits(&ours, &peer)
}

/// What the peer check reads from a process's token.
#[derive(Clone, Debug, PartialEq)]
struct Token {
    /// The user SID's bytes.
    user: Vec<u8>,
    /// The mandatory integrity level's RID (0x2000 medium, 0x3000 high, …).
    integrity: u32,
    app_container: bool,
    restricted: bool,
}

/// A peer drives this host only if it runs as this user, at this host's integrity level or
/// above (a host started elevated must not take orders from a normal process: that would get
/// round UAC), and isn't an AppContainer or a restricted token (a sandbox).
fn admits(ours: &Token, peer: &Token) -> bool {
    peer.user == ours.user && peer.integrity >= ours.integrity && !peer.app_container && !peer.restricted
}

pub fn detach(command: &mut Command) -> &mut Command {
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
}

/// Whether `sid` (a SID's bytes) is this process's user.
#[cfg(test)]
fn is_ours(sid: &[u8]) -> bool {
    current_user().is_some_and(|ours| ours == sid)
}

fn peer_pid(stream: &Stream) -> Option<u32> {
    let mut pid: u32 = 0;
    let mut returned: u32 = 0;
    // SAFETY: SIO_AF_UNIX_GETPEERPID writes one u32 into `pid` for a connected socket we own.
    let failed = unsafe {
        WSAIoctl(
            stream.as_raw_socket() as SOCKET,
            SIO_AF_UNIX_GETPEERPID,
            ptr::null(),
            0,
            (&mut pid as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
            &mut returned,
            ptr::null_mut(),
            None,
        )
    } != 0;
    (!failed && pid != 0).then_some(pid)
}

fn current_user() -> Option<Vec<u8>> {
    current_token().map(|token| token.user)
}

fn current_token() -> Option<Token> {
    // SAFETY: the pseudo handle for this process needs no closing.
    read_token(unsafe { GetCurrentProcess() })
}

fn process_token(pid: u32) -> Option<Token> {
    // SAFETY: a handle opened only to read the process's token; closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let token = read_token(process);
    // SAFETY: `process` was opened above.
    unsafe { CloseHandle(process) };
    token
}

#[cfg(test)]
fn process_user(pid: u32) -> Option<Vec<u8>> {
    process_token(pid).map(|token| token.user)
}

/// The facts the peer check needs from `process`'s token.
fn read_token(process: HANDLE) -> Option<Token> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: writes a token handle we close below.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let read = || -> Option<Token> {
        let user = token_info(token, TokenUser)?;
        let label = token_info(token, TokenIntegrityLevel)?;
        let app_container = token_info(token, TokenIsAppContainer)?;
        // SAFETY: each buffer holds what GetTokenInformation wrote for its class: a TOKEN_USER
        // and a TOKEN_MANDATORY_LABEL whose SIDs point into their buffers, and a u32.
        unsafe {
            let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let user = std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize).to_vec();
            let label: PSID = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
            let count = *GetSidSubAuthorityCount(label);
            let integrity = if count == 0 { 0 } else { *GetSidSubAuthority(label, u32::from(count) - 1) };
            let app_container = *app_container.as_ptr().cast::<u32>() != 0;
            let restricted = IsTokenRestricted(token) != 0;
            Some(Token { user, integrity, app_container, restricted })
        }
    };
    let facts = read();
    // SAFETY: `token` was opened above.
    unsafe { CloseHandle(token) };
    facts
}

/// One GetTokenInformation class, in an 8-byte-aligned buffer.
fn token_info(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Option<Vec<u64>> {
    let mut needed = 0;
    // SAFETY: the first call only reports the size needed.
    unsafe { GetTokenInformation(token, class, ptr::null_mut(), 0, &mut needed) };
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let size = (buffer.len() * 8) as u32;
    // SAFETY: `buffer` holds `size` bytes.
    let ok = unsafe { GetTokenInformation(token, class, buffer.as_mut_ptr().cast(), size, &mut needed) } != 0;
    ok.then_some(buffer)
}

/// This user's SID as text (`S-1-5-21-…`), for an SDDL string.
fn current_user_string() -> Option<String> {
    let mut sid = current_user()?;
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: `sid` holds a valid SID; the string is freed with LocalFree below.
    if unsafe { ConvertSidToStringSidW(sid.as_mut_ptr().cast(), &mut text) } == 0 {
        return None;
    }
    // SAFETY: `text` is a NUL-terminated wide string from the call above.
    let out = unsafe { wide_to_string(text) };
    unsafe { LocalFree(text.cast()) };
    Some(out)
}

/// Reads a NUL-terminated wide string.
unsafe fn wide_to_string(text: *const u16) -> String {
    let mut len = 0;
    // SAFETY: the caller passes a NUL-terminated string.
    unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// The access list this user's folders get: full control for this user, inherited by what is
/// made inside, and nothing inherited from the parent.
fn user_only_sddl() -> io::Result<String> {
    let sid = current_user_string().ok_or_else(io::Error::last_os_error)?;
    Ok(format!("O:{sid}D:P(A;OICI;FA;;;{sid})"))
}

fn restrict_to_user(dir: &Path) -> io::Result<()> {
    let sddl: Vec<u16> = user_only_sddl()?.encode_utf16().chain(Some(0)).collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: `sddl` is NUL-terminated; the descriptor is freed with LocalFree below.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, ptr::null_mut())
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let (mut present, mut defaulted) = (0, 0);
    let mut dacl: *mut ACL = ptr::null_mut();
    // SAFETY: reads the DACL pointer out of the descriptor made above.
    let found = unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) } != 0;
    let mut owner: PSID = ptr::null_mut();
    // SAFETY: reads the owner SID pointer out of the same descriptor.
    let owned = unsafe { GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted) } != 0 && !owner.is_null();
    let result = if found && present != 0 && owned {
        let name = wide(dir);
        const LIST: u32 = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
        // SAFETY: `name` is NUL-terminated; `owner` and `dacl` live in `descriptor` until it is
        // freed.
        let set = |what| unsafe { SetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, what, owner, ptr::null_mut(), dacl, ptr::null()) };
        // Owner and access list at once: a folder another user made (and so owns, able to
        // change its access list again) is ours afterwards, or refused if it won't let us take
        // it.
        let mut error = set(OWNER_SECURITY_INFORMATION | LIST);
        // Ours, but its list lets us only read, say: an owner may always change the list, but
        // needs the list's leave to set the owner, even to itself. The list first, then both.
        if error == ERROR_ACCESS_DENIED && set(LIST) == ERROR_SUCCESS {
            error = set(OWNER_SECURITY_INFORMATION | LIST);
        }
        if error == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(error as i32)) }
    } else {
        Err(io::Error::last_os_error())
    };
    // SAFETY: made by ConvertStringSecurityDescriptorToSecurityDescriptorW above.
    unsafe { LocalFree(descriptor) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertStringSidToSidW, GetNamedSecurityInfoW,
    };

    /// What `path`'s access list says: whether it is protected from inheritance, and each
    /// entry's type, flags, access mask and SID bytes. Also the list as SDDL, for messages.
    struct Dacl {
        protected: bool,
        entries: Vec<(u8, u8, u32, Vec<u8>)>,
        sddl: String,
    }

    fn dacl_of(path: &Path) -> Dacl {
        use windows_sys::Win32::Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER, AclSizeInformation, GetAce, GetAclInformation, GetSecurityDescriptorControl,
            SE_DACL_PROTECTED, ACL_SIZE_INFORMATION,
        };
        let name = wide(path);
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        let mut dacl: *mut ACL = ptr::null_mut();
        let error = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(error, ERROR_SUCCESS);
        let (mut control, mut revision) = (0u16, 0u32);
        assert_ne!(unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) }, 0);
        let mut size: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            GetAclInformation(dacl, (&mut size as *mut ACL_SIZE_INFORMATION).cast(), size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation)
        };
        assert_ne!(ok, 0);
        let mut entries = Vec::new();
        for index in 0..size.AceCount {
            let mut ace: *mut c_void = ptr::null_mut();
            assert_ne!(unsafe { GetAce(dacl, index, &mut ace) }, 0);
            let header = unsafe { &*ace.cast::<ACE_HEADER>() };
            // Every entry here is ACCESS_ALLOWED (type 0) or would fail the type check below.
            let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
            let sid = (&allowed.SidStart as *const u32).cast_mut().cast::<c_void>();
            let sid = unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize).to_vec() };
            entries.push((header.AceType, header.AceFlags, allowed.Mask, sid));
        }
        let mut text: *mut u16 = ptr::null_mut();
        let ok = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                ptr::null_mut(),
            )
        };
        assert_ne!(ok, 0);
        let sddl = unsafe { wide_to_string(text) };
        unsafe {
            LocalFree(text.cast());
            LocalFree(descriptor);
        }
        Dacl { protected: control & SE_DACL_PROTECTED != 0, entries, sddl }
    }

    fn sid(text: &str) -> Vec<u8> {
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let mut sid = ptr::null_mut();
        assert_ne!(unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) }, 0);
        let bytes = unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize).to_vec() };
        unsafe { LocalFree(sid) };
        bytes
    }

    #[test]
    fn the_host_folder_and_its_socket_admit_only_this_user() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("host");
        prepare_dir(&dir).unwrap();
        // One entry, allowing this user everything, inherited by what is made inside; nothing
        // inherited from the parent folder.
        const ALLOWED: u8 = 0; // ACCESS_ALLOWED_ACE_TYPE
        const INHERITED_BY_CHILDREN: u8 = 0x1 | 0x2; // OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
        const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
        let ours = current_user().unwrap();
        let folder = dacl_of(&dir);
        assert!(folder.protected, "{}", folder.sddl);
        assert_eq!(folder.entries, [(ALLOWED, INHERITED_BY_CHILDREN, FILE_ALL_ACCESS, ours.clone())], "{}", folder.sddl);
        // The socket inherits that one entry, and nothing else.
        let socket = dir.join("host.sock");
        let _listener = listen(&socket, || Ok(())).unwrap();
        let inherited = dacl_of(&socket);
        assert_eq!(inherited.entries.len(), 1, "{}", inherited.sddl);
        let (kind, _, mask, sid) = &inherited.entries[0];
        assert_eq!((*kind, *mask, sid), (ALLOWED, FILE_ALL_ACCESS, &ours), "{}", inherited.sddl);
        // A file where the folder should be is refused.
        let file = tmp.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert!(prepare_dir(&file).is_err());
    }

    #[test]
    fn a_folder_of_ours_we_may_only_read_is_taken_back() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        prepare_dir(&dir).unwrap();
        std::fs::write(dir.join("old"), "x").unwrap();
        let user = current_user_string().unwrap();
        let read_only = Command::new("icacls").arg(&dir).args(["/inheritance:r", "/grant:r", &format!("*{user}:(OI)(CI)RX")]).output().unwrap();
        assert!(read_only.status.success(), "{}", String::from_utf8_lossy(&read_only.stdout));
        assert!(std::fs::write(dir.join("new"), "x").is_err(), "{}", dacl_of(&dir).sddl);
        restrict_to_user(&dir).unwrap();
        std::fs::write(dir.join("new"), "x").unwrap();
        std::fs::write(dir.join("old"), "y").unwrap();
        assert!(only_this_user(&open_any(&dir).unwrap()).unwrap(), "{}", dacl_of(&dir).sddl);
    }

    #[test]
    fn a_file_in_a_private_folder_is_this_users_alone_until_others_are_let_in() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        prepare_dir(&dir).unwrap();
        let file = dir.join("mac_key");
        std::fs::write(&file, "x").unwrap();
        let ours = |path: &Path| only_this_user(&open_any(path).unwrap()).unwrap();
        assert!(ours(&dir));
        assert!(ours(&file));
        assert!(super::super::open_private(&file).is_ok());
        sync_dir(&dir).unwrap();
        // Replaced also while a reader has it open.
        let reader = super::super::open_private(&file).unwrap();
        std::fs::write(dir.join("new"), "y").unwrap();
        replace(&dir.join("new"), &file).unwrap();
        drop(reader);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "y");
        assert!(ours(&file));
        assert!(super::super::own_folder(&dir).unwrap() && !super::super::own_folder(&file).unwrap());
        // A junction to the folder (no privilege needed) is the link itself, so refused; so is a
        // link to the file, where this user may make one.
        let junction = tmp.path().join("junction");
        assert!(Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&junction).arg(&dir).output().unwrap().status.success());
        assert!(!ours(&junction));
        assert!(!super::super::own_folder(&junction).unwrap());
        let link = dir.join("link");
        match std::os::windows::fs::symlink_file(&file, &link) {
            Ok(()) => assert!(super::super::open_private(&link).is_err()),
            Err(error) => eprintln!("no file link made here: {error}"),
        }
        // Everyone (WD) may read it now: refused, as OpenSSH refuses such a key.
        let user = current_user_string().unwrap();
        let sddl: Vec<u16> = format!("D:P(A;;FA;;;{user})(A;;FR;;;WD)").encode_utf16().chain(Some(0)).collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        assert_ne!(unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, ptr::null_mut()) }, 0);
        let (mut present, mut defaulted) = (0, 0);
        let mut dacl: *mut ACL = ptr::null_mut();
        assert_ne!(unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }, 0);
        let name = wide(&file);
        let error = unsafe {
            SetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, ptr::null_mut(), ptr::null_mut(), dacl, ptr::null())
        };
        unsafe { LocalFree(descriptor) };
        assert_eq!(error, ERROR_SUCCESS);
        assert!(!ours(&file), "{}", dacl_of(&file).sddl);
        assert!(owned(&open_any(&file).unwrap()).unwrap(), "still ours, just not ours alone");
        assert!(super::super::open_private(&file).is_err());
    }

    #[test]
    fn a_peer_running_as_this_user_is_admitted_and_another_user_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("host");
        prepare_dir(&dir).unwrap();
        let socket = dir.join("host.sock");
        let listener = listen(&socket, || Ok(())).unwrap();
        let client = std::thread::spawn(move || {
            let mut stream = Stream::connect(&socket).unwrap();
            stream.write_all(b"hi").unwrap();
            stream
        });
        let (mut accepted, _) = listener.accept().unwrap();
        let mut hi = [0u8; 2];
        accepted.read_exact(&mut hi).unwrap();
        assert_eq!(&hi, b"hi");
        assert_eq!(peer_pid(&accepted), Some(std::process::id()));
        assert!(same_user(&accepted));
        drop(client.join().unwrap());

        // The comparison itself: LocalSystem and Everyone are not us; our own SID is.
        assert!(!is_ours(&sid("S-1-5-18")));
        assert!(!is_ours(&sid("S-1-1-0")));
        assert!(is_ours(&sid(&current_user_string().unwrap())));
        // A process that doesn't exist has no user.
        assert_eq!(process_user(u32::MAX - 3), None);
    }

    /// An elevated host takes no orders from a normal process of the same user, and no
    /// sandboxed process is admitted.
    #[test]
    fn a_peer_below_our_integrity_or_sandboxed_is_refused() {
        let ours = current_token().unwrap();
        assert!(!ours.app_container && !ours.restricted && ours.integrity >= 0x2000, "{ours:?}");
        assert!(admits(&ours, &ours));
        let elevated = Token { integrity: 0x3000, ..ours.clone() };
        let medium = Token { integrity: 0x2000, ..ours.clone() };
        assert!(!admits(&elevated, &medium), "an elevated host admitted a medium peer");
        assert!(admits(&medium, &elevated));
        let low = Token { integrity: 0x1000, ..ours.clone() };
        assert!(!admits(&ours, &low));
        assert!(!admits(&ours, &Token { app_container: true, ..ours.clone() }));
        assert!(!admits(&ours, &Token { restricted: true, ..ours.clone() }));
        assert!(!admits(&ours, &Token { user: sid("S-1-5-18"), ..ours.clone() }));
    }

    #[test]
    fn the_host_folder_is_owned_by_this_user() {
        use windows_sys::Win32::Security::Authorization::GetNamedSecurityInfoW;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("host");
        prepare_dir(&dir).unwrap();
        let name = wide(&dir);
        let (mut owner, mut descriptor): (PSID, PSECURITY_DESCRIPTOR) = (ptr::null_mut(), ptr::null_mut());
        let error = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(error, ERROR_SUCCESS);
        let owner = unsafe { std::slice::from_raw_parts(owner.cast::<u8>(), GetLengthSid(owner) as usize).to_vec() };
        unsafe { LocalFree(descriptor) };
        assert_eq!(owner, current_user().unwrap());
    }
}
