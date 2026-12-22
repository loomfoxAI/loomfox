//! Always allow: you let one bot run one exact, read-only shell command in one folder, from then
//! on, without asking.
//!
//! A rule is the bot, its company, the canonical folder it was allowed in and the command's exact
//! text, nothing wider: no prefixes, no other folders, no other tools. Rules live in Loomfox's
//! own state folder (`command-rules.json`), never in a folder a bot can write, and never in the
//! agent's own settings, so only Loomfox's permission hook decides what a rule covers
//! ([`covers`]).
//!
//! Only a plain call of a read-only program can have a rule ([`plain_input`]):
//! - its input holds only `command`, `description` and `timeout` (and `dangerouslyDisableSandbox`
//!   only when false);
//! - the command uses a short allowlist of characters (no quotes, `$`, `;`, `&`, `|`, `<`, `>`,
//!   backticks, globs or line breaks), so the shell runs it as the words it shows;
//! - its program is on [`PROGRAMS`], compared exactly (on a Mac `Cat` would still run cat):
//!   programs whose arguments pin what they do and that run nothing else. git is not on it: a bot
//!   that can write its repository's `.git/config` can make `git status` or `git diff` run a
//!   program of its own (`core.fsmonitor`, `diff.external`, a textconv driver);
//! - it names no path ([`no_path_operands`]): a path, even one inside the folder, can be a link a
//!   bot made to a file outside it, so nothing that reads files (cat, head, tail, wc) is on the
//!   list, and ls, du, df and stat take flags only, never one that follows links.
//!
//! The one normalization is trimming spaces at the ends.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::command::{canonical, write_private};
use crate::record_lock::RecordLock;

/// Read-only programs whose arguments pin what they do and that start no other program. Anything
/// else gets only Allow once or Deny.
pub const PROGRAMS: &[&str] = &["date", "uname", "ls", "pwd", "whoami", "id", "echo", "du", "df", "stat"];

/// Whether `program`'s arguments `args` name no path: no word with `/` or `..` at all, and for
/// every program but echo (whose words are only printed) flags only. date also takes a `+FORMAT`
/// but no flag that reads a file (`-f`, `-r`); ls, du and stat no flag that follows links.
fn no_path_operands(program: &str, args: &[&str]) -> bool {
    if args.iter().any(|arg| arg.contains('/') || arg.contains("..")) {
        return false;
    }
    match program {
        "echo" => true,
        "date" => args.iter().all(|arg| matches!(*arg, "-u" | "-R") || arg.starts_with('+')),
        "ls" | "du" | "stat" => args.iter().all(|arg| arg.starts_with('-') && !arg.starts_with("--") && !arg.contains('L') && !arg.contains('H')),
        _ => args.iter().all(|arg| arg.starts_with('-')),
    }
}

/// The Bash input keys a rule may cover. `dangerouslyDisableSandbox` is allowed only as false.
const INPUT_KEYS: &[&str] = &["command", "description", "timeout"];

/// One rule: `fox` in `company` may run exactly `command` in `cwd`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRule {
    /// The company folder, resolved.
    pub company: String,
    pub fox: String,
    /// The folder it was allowed in, canonical. A rule without one covers nothing.
    #[serde(default)]
    pub cwd: String,
    pub command: String,
    /// When you allowed it (RFC 3339).
    #[serde(default)]
    pub added: String,
}

impl CommandRule {
    /// Whether it can still cover anything: a folder, and a command that can still have a rule
    /// (one written before the allowlist, `cargo test` say, no longer counts).
    fn valid(&self) -> bool {
        !self.cwd.is_empty() && !self.fox.is_empty() && simple_command(&self.command) == Some(self.command.as_str())
    }
}

fn rules_file() -> Option<PathBuf> {
    crate::git::state_file("command-rules.json")
}

/// Every rule that can still cover something.
fn read_all() -> Vec<CommandRule> {
    rules_file()
        .and_then(|file| crate::read_regular(&file))
        .and_then(|text| serde_json::from_str::<Vec<CommandRule>>(&text).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(CommandRule::valid)
        .collect()
}

fn write_all(rules: &[CommandRule]) -> Result<(), String> {
    let file = rules_file().ok_or("No folder for Loomfox's own settings: set HOME.")?;
    let rules: Vec<&CommandRule> = rules.iter().filter(|rule| rule.valid()).collect();
    write_private(&file, &rules)
}

/// Changes the rules under their lock: reads the file, lets `change` change what it says now and
/// writes it back when `change` says it changed something. So two companies' answers, Settings
/// and a firing at once each keep their change. It is a last lock ([`RecordLock::take_last`]):
/// an Always allow answer adds its rule while it holds the approval's.
fn edit<T>(change: impl FnOnce(&mut Vec<CommandRule>) -> (bool, T)) -> Result<T, String> {
    let _lock = RecordLock::take_last("command-rules", "Always allow")?;
    let mut all = read_all();
    after_read();
    let (changed, out) = change(&mut all);
    if changed {
        write_all(&all)?;
    }
    Ok(out)
}

#[cfg(test)]
thread_local! {
    /// What a test does on this thread between reading the rules and writing them back.
    static AFTER_READ: std::cell::RefCell<Option<Box<dyn FnMut()>>> = std::cell::RefCell::new(None);
}

#[cfg(test)]
fn after_read() {
    AFTER_READ.with_borrow_mut(|then| then.as_mut().map(|then| then()));
}

#[cfg(not(test))]
fn after_read() {}

/// `text` as a rule would hold it, when it is one plain call of a program on [`PROGRAMS`]:
/// spaces at the ends trimmed, nothing else changed. None for anything else.
pub fn simple_command(text: &str) -> Option<&str> {
    let command = text.trim_matches(' ');
    if command.is_empty() || command.len() > 200 {
        return None;
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '/' | ':' | '=' | '@' | '%' | '+' | ',' | '-');
    if !command.chars().all(allowed) {
        return None;
    }
    let mut words = command.split(' ').filter(|word| !word.is_empty());
    let program = words.next()?;
    let args: Vec<&str> = words.collect();
    (PROGRAMS.contains(&program) && no_path_operands(program, &args)).then_some(command)
}

/// A Bash call's command as a rule would hold it, when the whole input can have one: only the
/// keys in [`INPUT_KEYS`] (and `dangerouslyDisableSandbox: false`), and a [`simple_command`].
pub fn plain_input(input: &serde_json::Value) -> Option<&str> {
    let object = input.as_object()?;
    let plain = object.iter().all(|(key, value)| INPUT_KEYS.contains(&key.as_str()) || (key == "dangerouslyDisableSandbox" && value == &serde_json::Value::Bool(false)));
    if !plain {
        return None;
    }
    object.get("command").and_then(serde_json::Value::as_str).and_then(simple_command)
}

/// What a Bash call asks besides its command and its description ("timeout", "run_in_background",
/// "dangerouslyDisableSandbox"), as one line of JSON for the approval to show. Empty when nothing.
pub fn extra_fields(input: &serde_json::Value) -> String {
    let Some(object) = input.as_object() else { return String::new() };
    let extra: serde_json::Map<String, serde_json::Value> =
        object.iter().filter(|(key, _)| !matches!(key.as_str(), "command" | "description")).map(|(key, value)| (key.clone(), value.clone())).collect();
    if extra.is_empty() { String::new() } else { serde_json::Value::Object(extra).to_string() }
}

/// Whether a call can have an Always allow rule: a Bash call whose whole input is plain.
pub fn can_always(tool: &str, input: &serde_json::Value) -> bool {
    tool == "Bash" && plain_input(input).is_some()
}

/// `cwd` resolved, as a rule holds it. None when it isn't a folder that exists.
fn canonical_cwd(cwd: &str) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    let path = Path::new(cwd).canonicalize().ok().filter(|path| path.is_dir())?;
    Some(path.to_string_lossy().into_owned())
}

/// Every rule for `company`, in the order you added them.
pub fn rules(company: &Path) -> Vec<CommandRule> {
    let company = canonical(company);
    read_all().into_iter().filter(|rule| rule.company == company).collect()
}

/// Lets `fox` in `company` run exactly `command` in folder `cwd` from now on. Refused unless it
/// can have a rule. Whether it is new: there was no such rule yet.
pub fn add_rule(company: &Path, fox: &str, cwd: &str, command: &str) -> Result<bool, String> {
    let (company, cwd, command) = rule_of(company, fox, cwd, command)?;
    edit(|all| {
        if all.iter().any(|rule| rule.company == company && rule.fox == fox && rule.cwd == cwd && rule.command == command) {
            return (false, false);
        }
        all.push(CommandRule { company, fox: fox.to_string(), cwd, command, added: crate::time::now() });
        (true, true)
    })
}

/// Takes back the rule [`add_rule`] made from the same words.
pub(super) fn take_back(company: &Path, fox: &str, cwd: &str, command: &str) -> Result<bool, String> {
    let (company, cwd, command) = rule_of(company, fox, cwd, command)?;
    remove_exact(&company, fox, &cwd, &command)
}

/// The company, folder and command a rule holds for these words.
fn rule_of(company: &Path, fox: &str, cwd: &str, command: &str) -> Result<(String, String, String), String> {
    let Some(command) = simple_command(command) else { return Err("Always allow is only for one plain read-only command.".into()) };
    if fox.is_empty() {
        return Err("Always allow needs the bot.".into());
    }
    let Some(cwd) = canonical_cwd(cwd) else { return Err("Always allow needs the folder the command runs in.".into()) };
    Ok((canonical(company), cwd, command.to_string()))
}

/// Takes back `fox`'s rule for `command` in `cwd`: it asks again next time. Whether there was one.
pub fn remove_rule(company: &Path, fox: &str, cwd: &str, command: &str) -> Result<bool, String> {
    remove_exact(&canonical(company), fox, cwd, command)
}

fn remove_exact(company: &str, fox: &str, cwd: &str, command: &str) -> Result<bool, String> {
    edit(|all| {
        let before = all.len();
        all.retain(|rule| !(rule.company == company && rule.fox == fox && rule.cwd == cwd && rule.command == command));
        let gone = all.len() != before;
        (gone, gone)
    })
}

/// Takes back every rule of `fox` in `company` (it was fired).
pub fn drop_rules(company: &Path, fox: &str) -> Result<(), String> {
    let company = canonical(company);
    edit(|all| {
        let before = all.len();
        all.retain(|rule| !(rule.company == company && rule.fox == fox));
        (all.len() != before, ())
    })
}

/// Whether a rule lets `fox` in `company` make this call in folder `cwd` unasked: a plain Bash
/// call ([`plain_input`]) whose command is exactly a rule's text, in exactly its folder.
pub fn covers(company: &Path, fox: &str, cwd: &str, tool: &str, input: &serde_json::Value) -> bool {
    if tool != "Bash" || fox.is_empty() {
        return false;
    }
    let Some(command) = plain_input(input) else { return false };
    let Some(cwd) = canonical_cwd(cwd) else { return false };
    let company = canonical(company);
    read_all().iter().any(|rule| rule.company == company && rule.fox == fox && rule.cwd == cwd && rule.command == command)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn new_company() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("co");
        std::fs::create_dir_all(path.join("projects/forge")).unwrap();
        std::fs::create_dir_all(path.join("projects/other")).unwrap();
        (dir, path)
    }

    fn isolate() {
        crate::git::use_trust_file_on_this_thread(tempfile::tempdir().unwrap().keep().join("trusted-repos.toml"));
    }

    fn bash(command: &str) -> serde_json::Value {
        json!({ "command": command })
    }

    fn forge(company: &Path) -> String {
        company.join("projects/forge").to_string_lossy().into_owned()
    }

    /// A state folder of its own, used on this thread: its trust file.
    fn own_state() -> PathBuf {
        let trust = tempfile::tempdir().unwrap().keep().join("trusted-repos.toml");
        crate::git::use_trust_file_on_this_thread(trust.clone());
        trust
    }

    /// `first` reads the rules, then waits while `second` runs from start to end (or until it has
    /// waited a moment, when it can't get in), then writes. Both use the state folder of `trust`,
    /// as every process of one Loomfox does.
    fn meet(trust: &Path, first: impl FnOnce() + Send + 'static, second: impl FnOnce() + Send + 'static) {
        let (read, was_read) = std::sync::mpsc::channel::<()>();
        let (go, may_go) = std::sync::mpsc::channel::<()>();
        let (one, two) = (trust.to_path_buf(), trust.to_path_buf());
        let first = std::thread::spawn(move || {
            crate::git::use_trust_file_on_this_thread(one);
            let mut once = Some((read, may_go));
            AFTER_READ.with_borrow_mut(|then| {
                *then = Some(Box::new(move || {
                    if let Some((read, may_go)) = once.take() {
                        read.send(()).unwrap();
                        may_go.recv().unwrap();
                    }
                }));
            });
            first();
        });
        was_read.recv().unwrap();
        let second = std::thread::spawn(move || {
            crate::git::use_trust_file_on_this_thread(two);
            second();
        });
        // Long enough for the second to have written, or to be waiting for the first.
        std::thread::sleep(std::time::Duration::from_millis(300));
        go.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap();
    }

    fn commands(company: &Path) -> Vec<String> {
        rules(company).into_iter().map(|rule| rule.command).collect()
    }

    #[test]
    fn two_companies_allowing_at_once_both_keep_their_rule() {
        let trust = own_state();
        let ((_one, north), (_two, south)) = (new_company(), new_company());
        let (a, b) = (north.clone(), south.clone());
        meet(&trust, move || assert!(add_rule(&a, "nadia", &forge(&a), "date -u").unwrap()), move || assert!(add_rule(&b, "reed", &forge(&b), "uname -a").unwrap()));
        assert_eq!(commands(&north), ["date -u"]);
        assert_eq!(commands(&south), ["uname -a"]);
    }

    #[test]
    fn a_rule_taken_back_while_another_is_added_stays_gone() {
        let trust = own_state();
        let (_dir, company) = new_company();
        add_rule(&company, "nadia", &forge(&company), "date -u").unwrap();
        let cwd = rules(&company)[0].cwd.clone();
        let (a, b) = (company.clone(), company.clone());
        meet(&trust, move || assert!(add_rule(&a, "nadia", &forge(&a), "pwd").unwrap()), move || assert!(remove_rule(&b, "nadia", &cwd, "date -u").unwrap()));
        assert_eq!(commands(&company), ["pwd"]);
    }

    #[test]
    fn a_rule_taken_back_and_one_added_at_the_same_moment_both_end_up_right() {
        let trust = own_state();
        let (_dir, company) = new_company();
        // Taken back while it reads, added meanwhile: the added one stays.
        add_rule(&company, "nadia", &forge(&company), "date -u").unwrap();
        let (a, b) = (company.clone(), company.clone());
        meet(&trust, move || assert!(take_back(&a, "nadia", &forge(&a), "date -u").unwrap()), move || assert!(add_rule(&b, "nadia", &forge(&b), "pwd").unwrap()));
        assert_eq!(commands(&company), ["pwd"]);
        // Added while it reads, taken back meanwhile: the taken one stays gone.
        let (a, b) = (company.clone(), company.clone());
        meet(&trust, move || assert!(add_rule(&a, "nadia", &forge(&a), "uname -a").unwrap()), move || assert!(take_back(&b, "nadia", &forge(&b), "pwd").unwrap()));
        assert_eq!(commands(&company), ["uname -a"]);
    }

    #[test]
    fn only_a_plain_read_only_program_can_have_a_rule() {
        for plain in ["date -u", "date +%Y-%m-%d", "ls -la", "du -sh", "df -h", "stat -x", "uname -a", "pwd", "whoami", "id -u", "echo hello there", "  date -u  "] {
            assert!(simple_command(plain).is_some(), "{plain:?}");
        }
        // Exactly the name: on a Mac's disk `Cat` or `DATE` would run the same program.
        for cased in ["DATE -u", "Ls", "Date", "PWD"] {
            assert_eq!(simple_command(cased), None, "{cased:?}");
        }
        // Nothing that names a path: any of them can be a link out of the folder.
        for path in [
            "cat README.md",
            "head -n 5 notes",
            "tail -f log",
            "wc -l src/main.rs",
            "ls -la src/",
            "ls src",
            "ls ..",
            "ls -L",
            "du -sh secrets",
            "du -L",
            "du --dereference",
            "stat link",
            "stat -L",
            "df /",
            "date -f dates",
            "date -r file",
            "echo ../x",
            "echo /etc/passwd",
            "id root",
        ] {
            assert_eq!(simple_command(path), None, "{path:?}");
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
            "date\trm",
            "ls *",
            "ls ~",
            "echo 'a'",
            "git log #x",
            "date\u{2028}rm",
            "dat\u{200b}e",
            "FOO=bar date",
            "./date",
            "/bin/date",
            "sh -c date",
            "env date",
            "python3 x.py",
            "find . -delete",
            // Not on the list: they run project code or other programs.
            "cargo test",
            "cargo build --release",
            "npm run build",
            "make",
            "git status",
            "git log --oneline",
            "git diff",
            "sort -o out in",
            "dates",
            "date2",
            "",
        ] {
            assert_eq!(simple_command(tricky), None, "{tricky:?}");
        }
    }

    #[test]
    fn a_call_with_any_other_input_key_cant_have_a_rule() {
        assert_eq!(plain_input(&json!({"command": "date -u", "description": "Show the date", "timeout": 5000})), Some("date -u"));
        assert_eq!(plain_input(&json!({"command": "date -u", "dangerouslyDisableSandbox": false})), Some("date -u"));
        for input in [
            json!({"command": "date -u", "dangerouslyDisableSandbox": true}),
            json!({"command": "date -u", "dangerouslyDisableSandbox": "false"}),
            json!({"command": "date -u", "run_in_background": true}),
            json!({"command": "date -u", "anything": 1}),
            json!({"cmd": "date -u"}),
            json!("date -u"),
        ] {
            assert_eq!(plain_input(&input), None, "{input}");
            assert!(!can_always("Bash", &input), "{input}");
        }
        assert!(!can_always("Edit", &bash("date -u")), "only Bash");
        assert_eq!(extra_fields(&json!({"command": "date -u", "description": "d"})), "");
        assert_eq!(extra_fields(&json!({"command": "date -u", "dangerouslyDisableSandbox": true})), r#"{"dangerouslyDisableSandbox":true}"#);
    }

    #[test]
    fn an_exact_match_in_its_folder_allows_and_anything_else_asks() {
        isolate();
        let (_dir, company) = new_company();
        let cwd = forge(&company);
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        assert!(covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(covers(&company, "mira", &format!("{cwd}/../forge"), "Bash", &bash("date -u")), "the same folder, resolved");
        assert!(covers(&company, "mira", &cwd, "Bash", &bash(" date -u ")), "spaces at the ends are the one normalization");
        for other in ["date", "date -u -R", "date  -u", "date -u\n", "date -u; rm -rf ~", "Date -u"] {
            assert!(!covers(&company, "mira", &cwd, "Bash", &bash(other)), "{other:?}");
        }
        assert!(!covers(&company, "mira", &cwd, "Bash", &json!({"command": "date -u", "dangerouslyDisableSandbox": true})));
        assert!(!covers(&company, "mira", &cwd, "Edit", &bash("date -u")), "another tool");
        // Another folder, a missing one, or none: asks.
        for elsewhere in [company.join("projects/other").to_string_lossy().into_owned(), company.to_string_lossy().into_owned(), format!("{cwd}/gone"), String::new()] {
            assert!(!covers(&company, "mira", &elsewhere, "Bash", &bash("date -u")), "{elsewhere}");
        }
        assert!(add_rule(&company, "mira", &cwd, "date -u && rm -rf ~").is_err(), "never stored");
        assert!(add_rule(&company, "mira", &cwd, "cargo test").is_err(), "not read-only");
        assert!(add_rule(&company, "mira", "", "date -u").is_err(), "needs its folder");
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        assert_eq!(rules(&company).len(), 1, "no duplicate");
        assert_eq!(rules(&company)[0].cwd, Path::new(&cwd).canonicalize().unwrap().to_string_lossy());
    }

    #[test]
    fn a_removed_rule_asks_again() {
        isolate();
        let (_dir, company) = new_company();
        let cwd = forge(&company);
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        let stored = rules(&company).remove(0).cwd;
        assert!(remove_rule(&company, "mira", &stored, "date -u").unwrap());
        assert!(!covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(!remove_rule(&company, "mira", &stored, "date -u").unwrap());
        assert!(rules(&company).is_empty());
    }

    #[test]
    fn a_fired_bots_rules_go() {
        isolate();
        let (_dir, company) = new_company();
        let cwd = forge(&company);
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        add_rule(&company, "mira", &cwd, "uname -a").unwrap();
        add_rule(&company, "nadia", &cwd, "date -u").unwrap();
        drop_rules(&company, "mira").unwrap();
        assert!(!covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(!covers(&company, "mira", &cwd, "Bash", &bash("uname -a")));
        assert!(covers(&company, "nadia", &cwd, "Bash", &bash("date -u")), "another bot keeps its own");
        drop_rules(&company, "mira").unwrap();
    }

    #[test]
    fn one_bots_rule_covers_no_other_bot_or_company() {
        isolate();
        let (_dir, company) = new_company();
        let (_other_dir, other) = new_company();
        let cwd = forge(&company);
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        assert!(!covers(&company, "nadia", &cwd, "Bash", &bash("date -u")));
        assert!(!covers(&company, "", &cwd, "Bash", &bash("date -u")));
        assert!(!covers(&other, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(rules(&other).is_empty());
    }

    #[test]
    fn a_rule_file_in_a_folder_a_bot_can_write_is_ignored() {
        isolate();
        let (_dir, company) = new_company();
        let cwd = Path::new(&forge(&company)).canonicalize().unwrap().to_string_lossy().into_owned();
        let rule = |command: &str, cwd: &str| CommandRule { company: canonical(&company), fox: "mira".into(), cwd: cwd.into(), command: command.into(), added: String::new() };
        let planted = serde_json::to_string(&[rule("date -u", &cwd)]).unwrap();
        for folder in [company.clone(), company.join("projects/forge"), company.join(".claude")] {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("command-rules.json"), &planted).unwrap();
        }
        assert!(!covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(rules(&company).is_empty());
        // Nor a link planted where Loomfox keeps its own: only a regular file is read.
        let file = rules_file().unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(company.join("command-rules.json"), &file).unwrap();
            assert!(!covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
            std::fs::remove_file(&file).unwrap();
        }
        // Rules from before (no folder, or a command no longer allowed) cover nothing and are
        // not listed.
        let old = serde_json::to_string(&[rule("date -u", ""), rule("cargo test", &cwd), rule("date; rm -rf ~", &cwd)]).unwrap();
        std::fs::write(&file, old).unwrap();
        for command in ["date -u", "cargo test", "date; rm -rf ~"] {
            assert!(!covers(&company, "mira", &cwd, "Bash", &bash(command)), "{command}");
        }
        assert!(rules(&company).is_empty());
    }
}
