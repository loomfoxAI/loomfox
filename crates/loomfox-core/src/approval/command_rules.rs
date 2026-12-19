//! Always allow: you let one bot run one exact shell command, from then on, without asking.
//!
//! A rule is the bot, its company and the command's exact text, nothing wider: no prefixes, no
//! folders, no other tools. Rules live in Loomfox's own state folder (`command-rules.json`),
//! never in a folder a bot can write, and never in the agent's own settings, so only Loomfox's
//! permission hook decides what a rule covers ([`covers`]), with the one match below.
//!
//! Only a single plain command can have a rule ([`simple_command`]): a short allowlist of
//! characters (no quotes, `$`, `;`, `&`, `|`, `<`, `>`, backticks, globs or line breaks), no
//! `NAME=value` in front, no program named by a path, and no shell, interpreter or launcher that
//! would run whatever its arguments say. The one normalization is trimming spaces at the ends.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::command::{canonical, write_private};

/// Programs that run whatever their arguments or another file say, so their exact text doesn't
/// pin what runs: never given a rule.
const RUNNERS: &[&str] = &[
    "sh", "bash", "zsh", "dash", "fish", "ksh", "csh", "tcsh", "env", "sudo", "doas", "su", "xargs", "eval", "exec", "command", "builtin",
    "nohup", "time", "timeout", "nice", "watch", "script", "osascript", "open", "python", "python2", "python3", "node", "deno", "bun",
    "perl", "ruby", "php", "lua", "awk", "gawk", "sed", "tclsh", "expect", "find", "ssh", "source", ".",
];

/// One rule: `fox` in `company` may run exactly `command`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRule {
    /// The company folder, resolved.
    pub company: String,
    pub fox: String,
    pub command: String,
    /// When you allowed it (RFC 3339).
    #[serde(default)]
    pub added: String,
}

fn rules_file() -> Option<PathBuf> {
    crate::git::state_file("command-rules.json")
}

fn read_all() -> Vec<CommandRule> {
    rules_file()
        .and_then(|file| crate::read_regular(&file))
        .and_then(|text| serde_json::from_str::<Vec<CommandRule>>(&text).ok())
        .unwrap_or_default()
}

fn write_all(rules: &[CommandRule]) -> Result<(), String> {
    let file = rules_file().ok_or("No folder for Loomfox's own settings: set HOME.")?;
    write_private(&file, &rules)
}

/// `text` as a rule would hold it, when it is one plain command that can have one: spaces at the
/// ends trimmed, nothing else changed. None for anything else.
pub fn simple_command(text: &str) -> Option<&str> {
    let command = text.trim_matches(' ');
    if command.is_empty() || command.len() > 200 {
        return None;
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '/' | ':' | '=' | '@' | '%' | '+' | ',' | '-');
    if !command.chars().all(allowed) {
        return None;
    }
    let program = command.split(' ').next()?;
    if program.contains('/') || program.contains('=') || program.starts_with('-') {
        return None;
    }
    let base = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if RUNNERS.contains(&program) || RUNNERS.contains(&base) {
        return None;
    }
    Some(command)
}

/// Whether a call can have an Always allow rule: a Bash call of one plain command.
pub fn can_always(tool: &str, target: &str) -> bool {
    tool == "Bash" && simple_command(target).is_some()
}

/// Every rule for `company`, in the order you added them.
pub fn rules(company: &Path) -> Vec<CommandRule> {
    let company = canonical(company);
    read_all().into_iter().filter(|rule| rule.company == company).collect()
}

/// Lets `fox` in `company` run exactly `command` from now on. Refused unless it can have a rule.
pub fn add_rule(company: &Path, fox: &str, command: &str) -> Result<(), String> {
    let Some(command) = simple_command(command) else { return Err("Always allow is only for one plain command.".into()) };
    if fox.is_empty() {
        return Err("Always allow needs the bot.".into());
    }
    let company = canonical(company);
    let mut all = read_all();
    if !all.iter().any(|rule| rule.company == company && rule.fox == fox && rule.command == command) {
        all.push(CommandRule { company, fox: fox.to_string(), command: command.to_string(), added: crate::time::now() });
    }
    write_all(&all)
}

/// Takes back `fox`'s rule for `command` in `company`: it asks again next time. Whether there was one.
pub fn remove_rule(company: &Path, fox: &str, command: &str) -> Result<bool, String> {
    let company = canonical(company);
    let mut all = read_all();
    let before = all.len();
    all.retain(|rule| !(rule.company == company && rule.fox == fox && rule.command == command));
    if all.len() == before {
        return Ok(false);
    }
    write_all(&all)?;
    Ok(true)
}

/// Whether a rule lets `fox` in `company` make this call unasked: a Bash call whose command,
/// trimmed of spaces at its ends, is still one plain command and is exactly a rule's text.
pub fn covers(company: &Path, fox: &str, tool: &str, input: &serde_json::Value) -> bool {
    if tool != "Bash" || fox.is_empty() {
        return false;
    }
    let Some(command) = input.get("command").and_then(serde_json::Value::as_str).and_then(simple_command) else { return false };
    let company = canonical(company);
    read_all().iter().any(|rule| rule.company == company && rule.fox == fox && rule.command == command)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn new_company() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("co");
        std::fs::create_dir_all(path.join("projects/forge")).unwrap();
        (dir, path)
    }

    fn bash(command: &str) -> serde_json::Value {
        json!({ "command": command })
    }

    #[test]
    fn only_one_plain_command_can_have_a_rule() {
        for plain in ["date -u", "git status", "ls -la src/", "cargo build --release", "npm run build", "git push origin task/2", "  date -u  "] {
            assert!(simple_command(plain).is_some(), "{plain:?}");
        }
        assert_eq!(simple_command("  date -u "), Some("date -u"));
        for tricky in [
            "date; rm -rf ~",
            "date && rm -rf ~",
            "date || rm -rf ~",
            "date | sh",
            "date `rm -rf ~`",
            "date $(rm -rf ~)",
            "echo $HOME",
            "date > /etc/x",
            "cat < /etc/passwd",
            "date\nrm -rf ~",
            "date\rrm",
            "date\trm",
            "date &",
            "ls *",
            "ls ~",
            "echo 'a'",
            "echo \"a\"",
            "echo a\\ b",
            "git log #x",
            "date\u{2028}rm",
            "dat\u{200b}e",
            "FOO=bar date",
            "PATH=/tmp date",
            "./run.sh",
            "/bin/date",
            "bin/date",
            "sh -c date",
            "bash -c date",
            "env date",
            "sudo date",
            "xargs rm",
            "python3 x.py",
            "python3.12 x.py",
            "node x.js",
            "perl -e 1",
            "osascript -e 1",
            "find . -delete",
            "-rf",
            "",
            "   ",
        ] {
            assert_eq!(simple_command(tricky), None, "{tricky:?}");
        }
        assert!(!can_always("Edit", "date -u"), "only Bash");
        assert!(can_always("Bash", "date -u"));
    }

    #[test]
    fn an_exact_match_allows_and_any_other_text_asks() {
        crate::git::use_trust_file_on_this_thread(tempfile::tempdir().unwrap().keep().join("trusted-repos.toml"));
        let (_dir, company) = new_company();
        add_rule(&company, "mira", "date -u").unwrap();
        assert!(covers(&company, "mira", "Bash", &bash("date -u")));
        assert!(covers(&company, "mira", "Bash", &bash(" date -u ")), "spaces at the ends are the one normalization");
        for other in ["date", "date -u -R", "date  -u", "date -u\n", "date -u; rm -rf ~", "Date -u", "date -u\u{2028}"] {
            assert!(!covers(&company, "mira", "Bash", &bash(other)), "{other:?}");
        }
        assert!(!covers(&company, "mira", "Edit", &bash("date -u")), "another tool");
        assert!(!covers(&company, "mira", "Bash", &json!({ "cmd": "date -u" })));
        assert!(add_rule(&company, "mira", "date -u && rm -rf ~").is_err(), "never stored");
        assert_eq!(rules(&company).len(), 1);
        add_rule(&company, "mira", "date -u").unwrap();
        assert_eq!(rules(&company).len(), 1, "no duplicate");
    }

    #[test]
    fn a_removed_rule_asks_again() {
        crate::git::use_trust_file_on_this_thread(tempfile::tempdir().unwrap().keep().join("trusted-repos.toml"));
        let (_dir, company) = new_company();
        add_rule(&company, "mira", "date -u").unwrap();
        assert!(remove_rule(&company, "mira", "date -u").unwrap());
        assert!(!covers(&company, "mira", "Bash", &bash("date -u")));
        assert!(!remove_rule(&company, "mira", "date -u").unwrap());
        assert!(rules(&company).is_empty());
    }

    #[test]
    fn one_bots_rule_covers_no_other_bot_or_company() {
        crate::git::use_trust_file_on_this_thread(tempfile::tempdir().unwrap().keep().join("trusted-repos.toml"));
        let (_dir, company) = new_company();
        let (_other_dir, other) = new_company();
        add_rule(&company, "mira", "date -u").unwrap();
        assert!(!covers(&company, "nadia", "Bash", &bash("date -u")));
        assert!(!covers(&company, "", "Bash", &bash("date -u")));
        assert!(!covers(&other, "mira", "Bash", &bash("date -u")));
        assert!(rules(&other).is_empty());
    }

    #[test]
    fn a_rule_file_in_a_folder_a_bot_can_write_is_ignored() {
        crate::git::use_trust_file_on_this_thread(tempfile::tempdir().unwrap().keep().join("trusted-repos.toml"));
        let (_dir, company) = new_company();
        let planted = serde_json::to_string(&[CommandRule { company: canonical(&company), fox: "mira".into(), command: "date -u".into(), added: String::new() }]).unwrap();
        for folder in [company.clone(), company.join("projects/forge"), company.join(".claude")] {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("command-rules.json"), &planted).unwrap();
        }
        assert!(!covers(&company, "mira", "Bash", &bash("date -u")));
        assert!(rules(&company).is_empty());
        // Nor a link planted where Loomfox keeps its own: only a regular file is read.
        #[cfg(unix)]
        {
            let file = rules_file().unwrap();
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(company.join("command-rules.json"), &file).unwrap();
            assert!(!covers(&company, "mira", "Bash", &bash("date -u")));
        }
        // A rule someone wrote by hand for a command that can't have one never covers it.
        let bad = serde_json::to_string(&[CommandRule { company: canonical(&company), fox: "mira".into(), command: "date; rm -rf ~".into(), added: String::new() }]).unwrap();
        let file = rules_file().unwrap();
        let _ = std::fs::remove_file(&file);
        std::fs::write(&file, bad).unwrap();
        assert!(!covers(&company, "mira", "Bash", &bash("date; rm -rf ~")));
    }
}
