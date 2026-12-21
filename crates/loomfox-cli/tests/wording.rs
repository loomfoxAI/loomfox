//! In the app and the CLI the AI worker is a "bot" (Claude Code, Codex and the like are
//! "agents"); foxes are only the art (portraits, the brand mark). This reads the user-facing
//! string literals of the app's shell and the CLI (and the CLI's doc comments, which are its help)
//! and fails on "fox", "foxes", "worker" or "workers" as a word.
//!
//! Not counted: literals without a space (probe ids, keys, file and asset names like
//! `fox-0.png`, the `worker` and `fox` command names), words joined to a path or name (`fox.toml`,
//! `foxes/`, `LOOMFOX_FOX`, `worker:<id>`, `--worker`), code in backticks, `loomfox fox …` and
//! `loomfox worker …` (the commands), flag placeholders like WORKER, and test modules.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn files() -> Vec<PathBuf> {
    let root = root();
    let mut out = vec![root.join("app/src/shell.rs"), root.join("app/src/main.rs"), root.join("app/src/ui_state.rs")];
    for dir in ["app/src/shell", "crates/loomfox-cli/src"] {
        let mut entries = Vec::new();
        rust_files(&root.join(dir), &mut entries);
        entries.sort();
        out.extend(entries);
    }
    out
}

/// The `.rs` files under `dir`, its layer folders included.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for path in std::fs::read_dir(dir).unwrap().filter_map(|entry| entry.ok().map(|entry| entry.path())) {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// The string literals of `source` (before its first test module), each with its line, and the
/// text of `///` doc comments when `docs`.
fn literals(source: &str, docs: bool) -> Vec<(usize, String)> {
    let source = source.split("#[cfg(test)]").next().unwrap_or(source);
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut line = 1;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            line += 1;
            i += 1;
        } else if ch == '/' && chars.get(i + 1) == Some(&'/') {
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            let comment: String = chars[start..i].iter().collect();
            if docs && comment.starts_with("///") {
                out.push((line, comment[3..].to_string()));
            }
        } else if ch == '\'' {
            // A char literal ('"', '\'') or a lifetime: skip the char literal only.
            if chars.get(i + 2) == Some(&'\'') {
                i += 3;
            } else if chars.get(i + 1) == Some(&'\\') && chars.get(i + 3) == Some(&'\'') {
                i += 4;
            } else {
                i += 1;
            }
        } else if ch == 'r' && chars.get(i + 1) == Some(&'#') {
            // r#"…"#
            let start_line = line;
            i += 3;
            let mut text = String::new();
            while i + 1 < chars.len() && !(chars[i] == '"' && chars[i + 1] == '#') {
                if chars[i] == '\n' {
                    line += 1;
                }
                text.push(chars[i]);
                i += 1;
            }
            i += 2;
            out.push((start_line, text));
        } else if ch == '"' {
            let start_line = line;
            i += 1;
            let mut text = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' {
                    // `\` at a line end joins lines; other escapes keep the next char.
                    if chars.get(i + 1) == Some(&'\n') {
                        line += 1;
                        i += 2;
                        while i < chars.len() && chars[i].is_whitespace() {
                            if chars[i] == '\n' {
                                line += 1;
                            }
                            i += 1;
                        }
                        text.push(' ');
                        continue;
                    }
                    text.push(chars[i]);
                    text.push(*chars.get(i + 1).unwrap_or(&' '));
                    i += 2;
                    continue;
                }
                if chars[i] == '\n' {
                    line += 1;
                }
                text.push(chars[i]);
                i += 1;
            }
            i += 1;
            out.push((start_line, text));
        } else {
            i += 1;
        }
    }
    out
}

/// "fox", "foxes", "worker" or "workers" as a word in user-facing text.
fn old_words(text: &str) -> Vec<String> {
    if !text.contains(char::is_whitespace) {
        return Vec::new();
    }
    let lower = text.to_lowercase();
    let bytes = lower.as_bytes();
    let joined = |byte: Option<&u8>| byte.is_some_and(|b| b.is_ascii_alphanumeric() || b"_-/.{`:<$".contains(b));
    let mut found = Vec::new();
    for word in ["fox", "worker"] {
        let mut from = 0;
        while let Some(at) = lower[from..].find(word) {
            let start = from + at;
            let mut end = start + word.len();
            let plural = if word == "fox" { "es" } else { "s" };
            if lower[end..].starts_with(plural) {
                end += plural.len();
            }
            let before = if start == 0 { None } else { bytes.get(start - 1) };
            let after = bytes.get(end);
            let next = bytes.get(end + 1);
            // A sentence-ending period or colon is fine; `.toml`, `worker:<id>` are names.
            let after_is_name = matches!(after, Some(b'.' | b':')) && next.is_some_and(|b| !b.is_ascii_whitespace());
            let after_joined = after.is_some_and(|b| b.is_ascii_alphanumeric() || b"_-/{<`".contains(b)) || after_is_name;
            // The commands, `loomfox fox …` and `loomfox worker …`; code in backticks; a flag's
            // placeholder such as WORKER.
            let command = lower[..start].ends_with("loomfox ");
            let code = lower[..start].matches('`').count() % 2 == 1;
            let placeholder = text[start..end].chars().all(|ch| ch.is_ascii_uppercase());
            if !joined(before) && !after_joined && !command && !code && !placeholder {
                found.push(text[start..end].to_string());
            }
            from = end;
        }
    }
    found
}

#[test]
fn the_app_and_cli_say_agent_not_worker_or_fox() {
    let mut problems = Vec::new();
    for file in files() {
        let source = std::fs::read_to_string(&file).unwrap();
        let docs = file.ends_with("cli.rs");
        for (line, text) in literals(&source, docs) {
            if !old_words(&text).is_empty() {
                let name = file.strip_prefix(root()).unwrap_or(&file).display().to_string();
                problems.push(format!("{name}:{line}: {}", text.trim()));
            }
        }
    }
    assert!(problems.is_empty(), "say \"bot\" in user-facing text:\n{}", problems.join("\n"));
}

#[test]
fn the_check_finds_what_it_should() {
    assert_eq!(old_words("New fox"), vec!["fox"]);
    assert_eq!(old_words("All 4 Foxes."), vec!["Foxes"]);
    assert_eq!(old_words("Hire a worker"), vec!["worker"]);
    assert_eq!(old_words("Pause all Workers."), vec!["Workers"]);
    assert!(old_words("Edit foxes/ren/fox.toml by hand").is_empty());
    assert!(old_words("fox-0.png").is_empty());
    assert!(old_words("Set LOOMFOX_FOX in the session").is_empty());
    assert!(old_words("`fox` is the old name; `loomfox fox list` works").is_empty());
    assert!(old_words("Run loomfox worker set ren, or send to worker:<id> with --worker ID").is_empty());
    assert!(old_words("Say who asks: --from WORKER, or `worker create`").is_empty());
    assert_eq!(literals("let a = \"one \\\n    two fox\"; // fox\n", false), vec![(1, "one  two fox".to_string())]);
}

#[test]
fn tests_never_use_your_home_folder() {
    loomfox_testenv::assert_isolated();
}
