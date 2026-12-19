//! What the channel and task composers share for attachments: a picked, dropped or pasted file
//! is held in the box, copied into the conversation's folder under a name a message can name
//! when sent, and the message names it (so the page shows it and the bot can read it).

/// The words in `text` that read like a file name or path (`script-ep15.md`,
/// `docs/plan.md`): a name, a dot and a short extension, no `://`, no leading `/` or `..`.
pub(in crate::shell) fn file_words(text: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '`' | '"' | '\'' | '<' | '>')) {
        let word = word.trim_end_matches(['.', ':', '!', '?']);
        let Some((stem, ext)) = word.rsplit_once('.') else { continue };
        // A one-letter stem is an abbreviation ("e.g"), not a file.
        let plain = stem.chars().count() > 1
            && (1..=5).contains(&ext.len())
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
            && ext.chars().any(|c| c.is_ascii_alphabetic())
            && !word.contains("://")
            && !word.starts_with('/')
            && !word.split('/').any(|part| part == ".." || part.is_empty())
            && word.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '/'));
        if plain && !out.contains(&word) {
            out.push(word);
        }
    }
    out
}

/// A file's name as a post can name it (see [`file_words`]): letters, digits, `.`, `-` and
/// `_`, other characters as `-`. "My Report (1).pdf" is `My-Report-1.pdf`.
pub(in crate::shell) fn attachable_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = if c.is_alphanumeric() || matches!(c, '.' | '_') { c } else { '-' };
        if c == '-' && (out.is_empty() || out.ends_with(['-', '.'])) {
            continue;
        }
        if c == '.' && out.ends_with('-') {
            out.pop();
        }
        out.push(c);
    }
    let out = out.trim_matches(['-', '.']).to_string();
    let (stem, ext) = out.rsplit_once('.').map(|(stem, ext)| (stem.to_string(), Some(ext.to_string()))).unwrap_or((out.clone(), None));
    // A one-letter stem reads as an abbreviation, not a file.
    let stem = if stem.chars().count() < 2 { format!("file-{stem}").trim_end_matches('-').to_string() } else { stem };
    match ext {
        Some(ext) => format!("{stem}.{ext}"),
        None => stem,
    }
}

/// Whether an attached file shows as a picture (what the app can draw: no HEIC).
pub(in crate::shell) fn is_image(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"))
}

/// A picture pasted into the box, saved as a file to attach like a picked one ("pasted-…png"
/// in the temp folder; sending copies it into the channel's folder).
pub(in crate::shell) fn save_pasted(image: &gpui::Image) -> Result<std::path::PathBuf, String> {
    let dir = std::env::temp_dir().join("loomfox-pasted");
    std::fs::create_dir_all(&dir).map_err(|error| format!("Couldn't keep the pasted picture: {error}"))?;
    let stamp = loomfox_core::time::now_secs();
    let path = dir.join(format!("pasted-{stamp}-{:x}.{}", image.id & 0xffff, image.format.extension()));
    std::fs::write(&path, &image.bytes).map_err(|error| format!("Couldn't keep the pasted picture: {error}"))?;
    Ok(path)
}

/// Copies `files` into `dir` (a channel's folder) under names a post can name, `-2`, `-3`…
/// added when another file has the name; their names, in order.
pub(in crate::shell) fn attach_into(dir: &std::path::Path, files: &[std::path::PathBuf]) -> Result<Vec<String>, String> {
    copy_into(dir, files, false)
}

/// [`attach_into`] for files sent before (a DM's Retry): each is opened without following a
/// link and copied from that handle, and only a regular file is; a file that has become a link
/// (or anything else) refuses the whole send.
pub(in crate::shell) fn attach_regular_into(dir: &std::path::Path, files: &[std::path::PathBuf]) -> Result<Vec<String>, String> {
    copy_into(dir, files, true)
}

/// `file` opened to read without following a link, refused unless it is a regular file.
fn open_regular(file: &std::path::Path) -> std::io::Result<std::fs::File> {
    let refused = || std::io::Error::other("it is no longer a plain file");
    #[cfg(unix)]
    let opened = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(file).map_err(|error| if error.raw_os_error() == Some(libc::ELOOP) { refused() } else { error })?
    };
    #[cfg(not(unix))]
    let opened = {
        if std::fs::symlink_metadata(file)?.file_type().is_symlink() {
            return Err(refused());
        }
        std::fs::File::open(file)?
    };
    if !opened.metadata()?.is_file() {
        return Err(refused());
    }
    Ok(opened)
}

fn copy_into(dir: &std::path::Path, files: &[std::path::PathBuf], no_links: bool) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("Couldn't make the channel's folder: {error}"))?;
    let mut names = Vec::new();
    for file in files {
        let shown = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let name = attachable_name(&shown);
        let (stem, ext) = match name.rsplit_once('.') {
            Some((stem, ext)) => (stem.to_string(), format!(".{ext}")),
            None => (name.clone(), String::new()),
        };
        // create_new: never write through something already there, a symlink a bot left
        // included (it would point the copy outside the folder).
        let mut target = dir.join(&name);
        let mut n = 2;
        let mut out = loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&target) {
                Ok(out) => break out,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => {
                    target = dir.join(format!("{stem}-{n}{ext}"));
                    n += 1;
                },
                Err(error) => return Err(format!("Couldn't attach {shown}: {error}")),
            }
        };
        let from = if no_links { open_regular(file) } else { std::fs::File::open(file) };
        let copied = from.and_then(|mut from| std::io::copy(&mut from, &mut out));
        if let Err(error) = copied {
            let _ = std::fs::remove_file(&target);
            return Err(format!("Couldn't attach {shown}: {error}"));
        }
        names.push(target.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default());
    }
    Ok(names)
}

/// Adds `paths` that are files to `held`, each once. Whether any was added.
pub(in crate::shell) fn add_unique(held: &mut Vec<std::path::PathBuf>, paths: impl IntoIterator<Item = std::path::PathBuf>) -> bool {
    let before = held.len();
    for path in paths.into_iter().filter(|path| path.is_file()) {
        if !held.contains(&path) {
            held.push(path);
        }
    }
    held.len() > before
}

/// What a held file's chip says under its name: its kind and size, "Image · 212 KB".
pub(in crate::shell) fn describe(path: &std::path::Path) -> String {
    let ext = path.extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_default();
    let kind = if is_image(path) {
        "Image".to_string()
    } else {
        match ext.as_str() {
            "txt" | "md" | "log" | "csv" | "json" | "toml" | "yaml" | "yml" => "Text".to_string(),
            "pdf" => "PDF".to_string(),
            "" => "File".to_string(),
            other => other.to_uppercase(),
        }
    };
    match std::fs::metadata(path) {
        Ok(meta) => {
            let bytes = meta.len();
            let size = if bytes >= 1_000_000 {
                format!("{:.1} MB", bytes as f64 / 1_000_000.0)
            } else {
                format!("{} KB", bytes.div_ceil(1000).max(1))
            };
            format!("{kind} · {size}")
        },
        Err(_) => kind,
    }
}

/// The Screenshot item: the system's own selection tool (⌘⇧4's), its picture saved as a file to
/// attach. `Ok(None)` when it was cancelled.
pub(in crate::shell) fn capture_screen() -> Result<Option<std::path::PathBuf>, String> {
    let dir = std::env::temp_dir().join("loomfox-pasted");
    std::fs::create_dir_all(&dir).map_err(|error| format!("Couldn't keep the screenshot: {error}"))?;
    let path = dir.join(format!("screenshot-{}.png", loomfox_core::time::now_secs()));
    std::process::Command::new("/usr/sbin/screencapture")
        .arg("-i")
        .arg("-x")
        .arg(&path)
        .status()
        .map_err(|error| format!("Couldn't take a screenshot: {error}"))?;
    Ok(path.is_file().then_some(path))
}

/// What ⌘V does in a box with a picture on the clipboard and no text (the box pastes text
/// itself): the picture, saved as a file to attach. `None` when the clipboard holds text or no
/// picture; the error when it couldn't be kept.
pub(in crate::shell) fn clipboard_picture(cx: &gpui::App) -> Option<Result<std::path::PathBuf, String>> {
    let item = cx.read_from_clipboard()?;
    if item.text().is_some() {
        return None;
    }
    let image = item.entries().iter().find_map(|entry| match entry {
        gpui::ClipboardEntry::Image(image) => Some(image.clone()),
        _ => None,
    })?;
    Some(save_pasted(&image))
}

/// What a key means in a chat box, the same in every composer (channels, threads, a task's chat):
/// ⌘V with a picture attaches it, Esc leaves the box, ↵ and ⌘↵ send (⇧↵ and ⌥↵ break the line).
/// While an IME composes (Korean, Japanese…) every key is the IME's, so none of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum BoxKey {
    PastePicture,
    /// ⌘U: Photos & Files.
    Attach,
    Leave,
    Send,
}

/// [`BoxKey`] for `keys` pressed in a box that is `composing` (an IME) and `focused`.
pub(in crate::shell) fn box_key(keys: &gpui::Keystroke, composing: bool, focused: bool, secondary: bool) -> Option<BoxKey> {
    if composing {
        return None;
    }
    match keys.key.as_str() {
        "v" if secondary && focused => Some(BoxKey::PastePicture),
        "u" if secondary && focused => Some(BoxKey::Attach),
        "escape" if focused => Some(BoxKey::Leave),
        _ if focused && crate::ui::input::sends_message(keys, false) => Some(BoxKey::Send),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &'static str) -> gpui::Keystroke {
        gpui::Keystroke::parse(text).unwrap()
    }

    #[test]
    fn a_box_key_means_the_same_in_every_composer() {
        assert_eq!(box_key(&key("enter"), false, true, false), Some(BoxKey::Send));
        assert_eq!(box_key(&key("cmd-enter"), false, true, true), Some(BoxKey::Send));
        assert_eq!(box_key(&key("shift-enter"), false, true, false), None);
        assert_eq!(box_key(&key("cmd-v"), false, true, true), Some(BoxKey::PastePicture));
        assert_eq!(box_key(&key("escape"), false, true, false), Some(BoxKey::Leave));
        assert_eq!(box_key(&key("cmd-u"), false, true, true), Some(BoxKey::Attach));
        // An IME's keys are its own, and a box that isn't focused takes none.
        for text in ["enter", "cmd-v", "cmd-u", "escape"] {
            assert_eq!(box_key(&key(text), true, true, true), None, "{text} while composing");
            assert_eq!(box_key(&key(text), false, false, true), None, "{text} unfocused");
        }
    }

    #[test]
    fn a_chip_says_the_kind_and_size_of_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let (png, log) = (dir.path().join("ci-failure.png"), dir.path().join("ci-log.txt"));
        std::fs::write(&png, vec![0u8; 212_000]).unwrap();
        std::fs::write(&log, vec![0u8; 18_000]).unwrap();
        assert_eq!(describe(&png), "Image · 212 KB");
        assert_eq!(describe(&log), "Text · 18 KB");
        assert_eq!(describe(&dir.path().join("gone.pdf")), "PDF");
    }

    #[test]
    fn dropped_and_picked_files_are_held_once_and_only_files() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.png"), dir.path().join("b.md"));
        std::fs::write(&a, "x").unwrap();
        std::fs::write(&b, "y").unwrap();
        let mut held = Vec::new();
        assert!(add_unique(&mut held, [a.clone(), a.clone(), dir.path().to_path_buf(), b.clone()]));
        assert_eq!(held, [a.clone(), b]);
        assert!(!add_unique(&mut held, [a]), "already held");
    }

    /// A file sent before that has become a link since is refused, and nothing is left in
    /// the folder; a plain file still goes.
    #[cfg(unix)]
    #[test]
    fn a_resent_file_that_became_a_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (secret, sent, folder) = (dir.path().join("secret.txt"), dir.path().join("notes.txt"), dir.path().join("dm"));
        std::fs::write(&secret, b"keys").unwrap();
        std::fs::write(&sent, b"notes").unwrap();
        assert_eq!(attach_regular_into(&folder, std::slice::from_ref(&sent)).unwrap(), ["notes.txt"]);
        std::fs::remove_file(&sent).unwrap();
        std::os::unix::fs::symlink(&secret, &sent).unwrap();
        let refused = attach_regular_into(&folder, std::slice::from_ref(&sent)).unwrap_err();
        assert!(refused.contains("no longer a plain file"), "{refused}");
        assert!(!folder.join("notes-2.txt").exists(), "nothing copied");
    }
}
