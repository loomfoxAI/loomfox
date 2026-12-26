//! Where a record belongs and who it is by, from what bots can't write.
//!
//! Bots work inside the company folder, so anything there (a `company.toml`, a bot folder, a
//! post's author) may be theirs. The company a file belongs to comes from the fixed folder layout
//! here, never from a search up the folders for a `company.toml`, which a bot could plant.

use std::path::{Path, PathBuf};

/// `dir` when it is a company folder (it has a `company.toml`).
fn company(dir: &Path) -> Option<PathBuf> {
    dir.join("company.toml").is_file().then(|| dir.to_path_buf())
}

/// The company the channel in `dir`, named `name`, belongs to: `{company}/channels/{name}`, or
/// `{company}/notes` for your notes.
pub fn channel_company(dir: &Path, name: &str) -> Option<PathBuf> {
    let parent = dir.parent()?;
    if parent.file_name().is_some_and(|folder| folder == "channels") {
        return company(parent.parent()?);
    }
    if name == "notes" && dir.file_name().is_some_and(|folder| folder == "notes") {
        return company(parent);
    }
    None
}

/// The company a session record belongs to: `{company}/{channels,projects,direct}/{name}/sessions/{file}`,
/// or `{company}/notes/sessions/{file}`. Anything else belongs to none.
pub fn session_company(file: &Path) -> Option<PathBuf> {
    let sessions = file.parent()?;
    if sessions.file_name().is_none_or(|folder| folder != "sessions") {
        return None;
    }
    let owner = sessions.parent()?;
    if owner.file_name().is_some_and(|folder| folder == "notes")
        && let Some(found) = owner.parent().and_then(company)
    {
        return Some(found);
    }
    let kind = owner.parent()?;
    if !kind.file_name().is_some_and(|folder| folder == "channels" || folder == "projects" || folder == "direct") {
        return None;
    }
    company(kind.parent()?)
}

/// The company an approval's file belongs to: `{company}/approvals/{file}`.
pub fn approval_company(file: &Path) -> Option<PathBuf> {
    let dir = file.parent()?;
    if dir.file_name().is_none_or(|folder| folder != "approvals") {
        return None;
    }
    company(dir.parent()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `company.toml` a bot plants in a folder it works in names no company: only the folder
    /// at the layout's place counts.
    #[test]
    fn a_planted_company_toml_is_never_the_company() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("acme");
        for sub in ["channels/general/sessions", "projects/shop/sessions", "direct/fern/sessions", "notes/sessions", "approvals"] {
            std::fs::create_dir_all(real.join(sub)).unwrap();
        }
        std::fs::write(real.join("company.toml"), "name = \"Acme\"\n").unwrap();
        for planted in ["channels/general", "channels/general/sessions", "projects/shop", "direct/fern"] {
            std::fs::write(real.join(planted).join("company.toml"), "name = \"Fake\"\n").unwrap();
        }
        let file = |sub: &str| real.join(sub).join("x.jsonl");
        for sub in ["channels/general/sessions", "projects/shop/sessions", "direct/fern/sessions", "notes/sessions"] {
            assert_eq!(session_company(&file(sub)), Some(real.clone()), "{sub}");
        }
        assert_eq!(approval_company(&real.join("approvals/3-ship.md")), Some(real.clone()));
        assert_eq!(channel_company(&real.join("channels/general"), "general"), Some(real.clone()));
        assert_eq!(channel_company(&real.join("notes"), "notes"), Some(real.clone()));
        // Out of the layout: a session file one folder deeper, or straight in the company.
        let deeper = real.join("channels/general/sessions/sub");
        std::fs::create_dir_all(&deeper).unwrap();
        std::fs::create_dir_all(deeper.join("sessions")).unwrap();
        assert_eq!(session_company(&deeper.join("sessions/x.jsonl")), None);
        assert_eq!(session_company(&real.join("x.jsonl")), None);
        assert_eq!(approval_company(&real.join("channels/general/x.md")), None);
    }
}
