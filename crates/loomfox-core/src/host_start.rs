//! A one-time ticket a Loomfox program hands the session host it starts, so the host can tell
//! it was started on purpose by Loomfox and not by a program a bot left running.
//!
//! The starter keeps the ticket's digest in the app's state folder
//! ([`crate::platform::trusted_state_dir`]) and hands the ticket itself to the host on its
//! standard input, which nothing else holds. The host redeems it once: the digest's file is
//! removed as it is checked, so a ticket never counts twice, and one older than [`MAX_AGE`]
//! never counts. A process that reads the state folder sees only digests.

use std::path::{Path, PathBuf};

/// Set on a host started with a ticket on its standard input.
pub const VAR: &str = "LOOMFOX_HOST_TICKET";

/// How long a ticket waits for its host.
pub const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(60);

/// The longest ticket a host reads (hex of 32 bytes, with room to spare).
pub const MAX_LEN: u64 = 128;

fn tickets(state: &Path) -> PathBuf {
    state.join("host-start")
}

fn digest(ticket: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(ticket.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 32 random bytes from the system, as hex: a secret no other process can guess.
pub fn secret() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A new ticket for a host to be started, its digest kept in `state`: None when no randomness
/// or the folder can't be written.
pub fn issue(state: &Path) -> Option<String> {
    let ticket = secret()?;
    let dir = tickets(state);
    std::fs::create_dir_all(&dir).ok()?;
    // Tickets no host redeemed (one that never started) go once they are stale.
    for entry in crate::list_dir(&dir) {
        if std::fs::metadata(&entry.path).ok().and_then(|meta| meta.modified().ok()).and_then(|at| at.elapsed().ok()).is_some_and(|age| age > MAX_AGE) {
            let _ = std::fs::remove_file(&entry.path);
        }
    }
    let mut file = std::fs::OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
    file.open(dir.join(digest(&ticket))).ok()?;
    Some(ticket)
}

/// Whether `ticket` was issued in `state` ([`issue`]) less than [`MAX_AGE`] ago and not
/// redeemed yet; it is redeemed now, so it never counts again.
pub fn redeem(state: &Path, ticket: &str) -> bool {
    let ticket = ticket.trim();
    if ticket.len() != 64 || !ticket.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return false;
    }
    let file = tickets(state).join(digest(ticket));
    let fresh = std::fs::symlink_metadata(&file)
        .ok()
        .filter(std::fs::Metadata::is_file)
        .and_then(|meta| meta.modified().ok())
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age <= MAX_AGE);
    // Only one host removes it.
    std::fs::remove_file(&file).is_ok() && fresh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ticket_counts_once_and_only_as_issued() {
        let state = tempfile::tempdir().unwrap();
        let ticket = issue(state.path()).unwrap();
        // The folder holds only its digest.
        let kept: Vec<String> = crate::list_dir(&tickets(state.path())).into_iter().map(|entry| entry.name).collect();
        assert_eq!(kept, [digest(&ticket)]);
        assert!(!redeem(state.path(), &digest(&ticket)), "its digest is no ticket");
        assert!(!redeem(state.path(), &"0".repeat(64)));
        assert!(!redeem(state.path(), "../x"));
        assert!(redeem(state.path(), &format!("{ticket}\n")));
        assert!(!redeem(state.path(), &ticket), "once");
        // Issued in another folder: no.
        let other = tempfile::tempdir().unwrap();
        let elsewhere = issue(other.path()).unwrap();
        assert!(!redeem(state.path(), &elsewhere));
        // A stale one: no.
        let stale = issue(state.path()).unwrap();
        let file = std::fs::File::options().write(true).open(tickets(state.path()).join(digest(&stale))).unwrap();
        file.set_modified(std::time::SystemTime::now() - MAX_AGE - std::time::Duration::from_secs(5)).unwrap();
        assert!(!redeem(state.path(), &stale));
    }
}
