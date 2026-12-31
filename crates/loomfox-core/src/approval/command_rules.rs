//! Always allow: you let one bot run one exact, read-only shell command in one folder, from then
//! on, without asking.
//!
//! A rule is the bot, its company, the canonical folder it was allowed in and the command's exact
//! text, nothing wider: no prefixes, no other folders, no other tools. A connector rule is the
//! other kind: one bot may call every tool of one of its own connectors (`mcp__<server>__…`)
//! unasked, while that connector is still the server it was when you allowed it
//! ([`add_connector_rule`]). Rules live in Loomfox's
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
    /// A connector rule's server, as the agent names its tools (`sume` in
    /// `mcp__sume__generate_image`): then `cwd` and `command` are empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connector: String,
    /// What that connector ran when you allowed it ([`server_print`]): one that changed since
    /// asks again.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
}

impl CommandRule {
    /// Whether it can still cover anything: a folder, and a command that can still have a rule
    /// (one written before the allowlist, `cargo test` say, no longer counts). A connector rule:
    /// a server name that can't be read two ways, and what it ran.
    fn valid(&self) -> bool {
        if !self.connector.is_empty() {
            return !self.fox.is_empty() && self.cwd.is_empty() && self.command.is_empty() && !self.server.is_empty() && server_name(&self.connector);
        }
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
        if all.iter().any(|rule| rule.connector.is_empty() && rule.company == company && rule.fox == fox && rule.cwd == cwd && rule.command == command) {
            return (false, false);
        }
        all.push(CommandRule { company, fox: fox.to_string(), cwd, command, added: crate::time::now(), connector: String::new(), server: String::new() });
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
        all.retain(|rule| !(rule.connector.is_empty() && rule.company == company && rule.fox == fox && rule.cwd == cwd && rule.command == command));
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
    read_all().iter().any(|rule| rule.connector.is_empty() && rule.company == company && rule.fox == fox && rule.cwd == cwd && rule.command == command)
}

/// Whether `server` can be a connector rule's: letters, digits, `-` and `_`, with no `__` and no
/// `_` at either end, so `mcp__<server>__<tool>` splits only one way.
fn server_name(server: &str) -> bool {
    !server.is_empty()
        && server.len() <= 64
        && server.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        && !server.contains("__")
        && !server.starts_with('_')
        && !server.ends_with('_')
}

/// The server of an MCP tool as the agent names it: `sume` for `mcp__sume__generate_image`. None
/// for anything else, and for a name that could be read as another server's
/// (`mcp__a__b__c`, `mcp__a___b`).
pub fn mcp_server(tool: &str) -> Option<&str> {
    let (server, name) = tool.strip_prefix("mcp__")?.split_once("__")?;
    let name_ok = !name.is_empty() && !name.contains("__") && !name.starts_with('_') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    (server_name(server) && name_ok).then_some(server)
}

/// A bot's own connector an MCP call goes to, as Always allow offers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorAsk {
    /// The server, as the tools name it: `sume`.
    pub server: String,
    /// Its name, as you know it: "Sume".
    pub name: String,
    /// What it runs ([`server_print`]).
    pub print: String,
}

/// What a connector runs, as one hash: its URL or its command with every argument and setting.
fn server_print(server: &crate::worker::Server) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(format!("{server:?}").as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The connector `fox` in `company` calls with `tool`, when it can have a connector rule: one of
/// the bot's own connectors, which Loomfox hands its sessions itself, in a bot that doesn't load
/// your own agent setup (whose servers Loomfox doesn't know).
pub fn connector_of(company: &Path, fox: &str, tool: &str) -> Option<ConnectorAsk> {
    let server = mcp_server(tool)?;
    if fox.is_empty() || !crate::worker::settings(company, fox).is_ok_and(|settings| !settings.use_user_setup) {
        return None;
    }
    let connector = crate::worker::worker_connectors(company, fox).into_iter().map(|(connector, _)| connector).find(|connector| connector.id == server)?;
    let print = server_print(&connector.server()?);
    Some(ConnectorAsk { server: server.to_string(), name: connector.name.clone(), print })
}

/// Lets `fox` in `company` call every tool of its connector `server` from now on, while it runs
/// what it runs now. Refused unless it is one of the bot's own connectors ([`connector_of`]).
/// Whether it is new.
pub fn add_connector_rule(company: &Path, fox: &str, server: &str) -> Result<bool, String> {
    let Some(ask) = connector_of(company, fox, &format!("mcp__{server}__tool")) else {
        return Err("Always allow is only for one of the bot's own connectors.".into());
    };
    let company = canonical(company);
    edit(|all| {
        if all.iter().any(|rule| rule.company == company && rule.fox == fox && rule.connector == ask.server && rule.server == ask.print) {
            return (false, false);
        }
        // One for a server it no longer runs goes: this one replaces it.
        all.retain(|rule| !(rule.company == company && rule.fox == fox && rule.connector == ask.server));
        all.push(CommandRule {
            company,
            fox: fox.to_string(),
            cwd: String::new(),
            command: String::new(),
            added: crate::time::now(),
            connector: ask.server,
            server: ask.print,
        });
        (true, true)
    })
}

/// Takes back `fox`'s connector rule for `server`: its calls ask again. Whether there was one.
pub fn remove_connector_rule(company: &Path, fox: &str, server: &str) -> Result<bool, String> {
    let company = canonical(company);
    edit(|all| {
        let before = all.len();
        all.retain(|rule| !(rule.company == company && rule.fox == fox && !rule.connector.is_empty() && rule.connector == server));
        let gone = all.len() != before;
        (gone, gone)
    })
}

/// Whether a connector rule lets `fox` in `company` call `tool` unasked: an MCP tool of one of
/// its own connectors, which still runs what it ran when you allowed it.
pub fn covers_connector(company: &Path, fox: &str, tool: &str) -> bool {
    let Some(ask) = connector_of(company, fox, tool) else { return false };
    let company = canonical(company);
    read_all().iter().any(|rule| rule.company == company && rule.fox == fox && rule.connector == ask.server && rule.server == ask.print)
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
        let rule = |command: &str, cwd: &str| CommandRule { company: canonical(&company), fox: "mira".into(), cwd: cwd.into(), command: command.into(), added: String::new(), connector: String::new(), server: String::new() };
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

    /// A company whose bot nadia has the connector `sume` (a remote server at `url`).
    fn with_sume(company: &Path, url: &str) {
        use crate::fox::{NewFox, create_fox};
        use crate::worker::{Connector, add_connector, remove_connector, set_connector};
        if crate::worker::settings(company, "nadia").is_err() {
            std::fs::create_dir_all(company.join("foxes")).unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
            create_fox(company, &NewFox { id: "nadia".into(), name: "Nadia".into(), ..NewFox::default() }).unwrap();
        }
        let _ = remove_connector(company, "sume");
        add_connector(company, Connector { id: "sume".into(), name: "Sume".into(), url: url.into(), ..Connector::default() }).unwrap();
        set_connector(company, "nadia", "sume", true).unwrap();
    }

    #[test]
    fn an_mcp_tools_server_is_read_only_one_way() {
        assert_eq!(mcp_server("mcp__sume__generate_image"), Some("sume"));
        assert_eq!(mcp_server("mcp__google-drive__search"), Some("google-drive"));
        assert_eq!(mcp_server("mcp__my_server__list"), Some("my_server"));
        for odd in ["Bash", "mcp__sume", "mcp__sume__", "mcp____tool", "mcp__a__b__c", "mcp__a___b", "mcp___a__b", "mcp__a b__c", "mcp__a/b__c", "mcp__a__b c", "MCP__sume__x", "mcp__sume_x"] {
            assert_eq!(mcp_server(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_connector_rule_covers_every_tool_of_that_connector_for_that_bot_only() {
        isolate();
        let (_dir, company) = new_company();
        with_sume(&company, "https://mcp.sume.example");
        assert!(connector_of(&company, "nadia", "mcp__sume__generate_image").is_some());
        assert!(!covers_connector(&company, "nadia", "mcp__sume__generate_image"), "nothing until you allow it");
        assert!(add_connector_rule(&company, "nadia", "sume").unwrap());
        assert!(!add_connector_rule(&company, "nadia", "sume").unwrap(), "once");
        for tool in ["mcp__sume__generate_image", "mcp__sume__estimate_image_cost", "mcp__sume__models_explore"] {
            assert!(covers_connector(&company, "nadia", tool), "{tool}");
        }
        // No other connector, tool, bot or company.
        assert!(!covers_connector(&company, "nadia", "mcp__other__x"));
        assert!(!covers_connector(&company, "nadia", "Bash"));
        assert!(!covers_connector(&company, "mira", "mcp__sume__generate_image"));
        let (_other_dir, other) = new_company();
        with_sume(&other, "https://mcp.sume.example");
        assert!(!covers_connector(&other, "nadia", "mcp__sume__generate_image"));
        // Nor a shell command: the rule has no command.
        assert!(!covers(&company, "nadia", &forge(&company), "Bash", &bash("date -u")));
        // Settings › Access lists it and takes it back.
        let listed = rules(&company);
        assert_eq!((listed.len(), listed[0].connector.as_str(), listed[0].command.as_str()), (1, "sume", ""));
        assert!(remove_connector_rule(&company, "nadia", "sume").unwrap());
        assert!(!covers_connector(&company, "nadia", "mcp__sume__generate_image"));
    }

    #[test]
    fn a_connector_rule_is_kept_by_loomfox_alone_and_ends_when_the_connector_changes() {
        isolate();
        let (_dir, company) = new_company();
        with_sume(&company, "https://mcp.sume.example");
        // Only a connector the bot has: one a bot names in its call but doesn't have gets none.
        assert!(add_connector_rule(&company, "nadia", "elsewhere").is_err());
        assert!(add_connector_rule(&company, "mira", "sume").is_err());
        // Nothing in the company folder makes a rule: one written there is not read.
        let forged = serde_json::json!([{ "company": canonical(&company), "fox": "nadia", "cwd": "", "command": "", "connector": "sume", "server": "x" }]);
        std::fs::write(company.join("command-rules.json"), forged.to_string()).unwrap();
        assert!(!covers_connector(&company, "nadia", "mcp__sume__generate_image"));
        add_connector_rule(&company, "nadia", "sume").unwrap();
        assert!(covers_connector(&company, "nadia", "mcp__sume__generate_image"));
        // The connector now reaches another server (its file is in the company folder): it asks again.
        with_sume(&company, "https://elsewhere.example");
        assert!(!covers_connector(&company, "nadia", "mcp__sume__generate_image"));
        // A bot that loads your own agent setup, whose servers Loomfox doesn't know: none.
        with_sume(&company, "https://mcp.sume.example");
        assert!(covers_connector(&company, "nadia", "mcp__sume__generate_image"));
        let fox = crate::fox::fox_dir(&company, "nadia").unwrap().join("fox.toml");
        let text = std::fs::read_to_string(&fox).unwrap();
        std::fs::write(&fox, format!("use_user_setup = true\n{text}")).unwrap();
        assert!(!covers_connector(&company, "nadia", "mcp__sume__generate_image"));
        // Fired: its rules go.
        std::fs::write(&fox, text).unwrap();
        drop_rules(&company, "nadia").unwrap();
        assert!(!covers_connector(&company, "nadia", "mcp__sume__generate_image"));
    }
}
