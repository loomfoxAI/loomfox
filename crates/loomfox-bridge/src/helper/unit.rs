//! The phone helper as a service of yours, started at sign-in and started again if it stops:
//!
//! - macOS: a LaunchAgent, `~/Library/LaunchAgents/<label>.plist`, loaded with
//!   `launchctl bootstrap gui/<uid>`; off is `launchctl disable` (which lasts through sign-in)
//!   and `bootout`.
//! - Windows: a Task Scheduler task at your sign-in (`schtasks /Create /XML`), restarted when it
//!   fails, with no time limit and no battery rules; off is `/Change /DISABLE` and `/End`.
//! - Linux: a systemd user unit, `~/.config/systemd/user/<name>.service`, `enable --now`; off is
//!   `disable --now`. Without lingering it runs only while you are signed in.
//!
//! Loomfox installs, repairs and removes it; nobody types these. Every command goes through a
//! [`Runner`], so tests check them with a stand-in and never touch the system's services.

use std::path::{Path, PathBuf};

/// The service's name in release builds. A debug build adds a mark of its state folder, so a
/// build being worked on never replaces (or removes) the installed app's helper.
pub const LABEL: &str = "si.loomfox.phone-helper";

/// The argument the program is started with.
pub const ARG: &str = "phone-helper";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

impl Os {
    pub const THIS: Os = if cfg!(target_os = "macos") {
        Os::Mac
    } else if cfg!(windows) {
        Os::Windows
    } else {
        Os::Linux
    };
}

/// What a command printed, and whether it succeeded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ran {
    pub ok: bool,
    pub out: String,
}

/// Runs the system's service commands (`launchctl`, `schtasks`, `systemctl`, `loginctl`).
pub trait Runner: Send + Sync {
    fn run(&self, program: &str, args: &[String]) -> Result<Ran, String>;
}

/// The real commands. Unit tests can't make one: they use a stand-in.
pub struct SystemRunner(());

impl SystemRunner {
    pub fn new() -> Result<Self, String> {
        if cfg!(test) {
            return Err("Tests never touch the system's services.".into());
        }
        Ok(Self(()))
    }
}

impl Runner for SystemRunner {
    fn run(&self, program: &str, args: &[String]) -> Result<Ran, String> {
        let mut command = std::process::Command::new(program);
        command.args(args).stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let out = command.output().map_err(|error| format!("{program}: {error}"))?;
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        Ok(Ran { ok: out.status.success(), out: text.trim().chars().take(500).collect() })
    }
}

/// The helper's service on one computer.
#[derive(Clone, Debug)]
pub struct Unit {
    pub os: Os,
    /// The home folder (`~/Library/LaunchAgents`, `~/.config/systemd/user` are in it).
    pub home: PathBuf,
    /// Loomfox's private state folder (the Windows task's XML is kept there).
    pub state: PathBuf,
    /// The program to start: the app inside its signed bundle.
    pub program: PathBuf,
    /// Its arguments after [`ARG`] (`--root`, `--host-dir`, …).
    pub args: Vec<String>,
    /// The service's name ([`label`]).
    pub label: String,
    /// Your user id (macOS's gui domain, Linux's `loginctl`).
    pub uid: u32,
    /// `DOMAIN\user` on Windows: the task starts at that user's sign-in.
    pub user: String,
    /// Linux: `XDG_CONFIG_HOME`, when set.
    pub config_home: Option<PathBuf>,
}

/// The service's name for the state folder `state`: [`LABEL`] in release builds.
pub fn label(state: &Path) -> String {
    if cfg!(debug_assertions) {
        // FNV-1a: stable across runs and builds, unlike std's hasher.
        let hash = state.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
        format!("{LABEL}.dev-{:08x}", hash as u32)
    } else {
        LABEL.to_string()
    }
}

/// Your user id, and on Windows `DOMAIN\\user` (the task starts at that user's sign-in).
pub fn this_user() -> (u32, String) {
    #[cfg(unix)]
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    #[cfg(not(unix))]
    let uid = 0;
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    let user = if cfg!(windows) { format!("{}\\{}", var("USERDOMAIN"), var("USERNAME")) } else { var("USER") };
    (uid, user)
}

impl Unit {
    /// Where its definition is kept: the plist, the task's XML, the unit file.
    pub fn file(&self) -> PathBuf {
        match self.os {
            Os::Mac => self.home.join("Library/LaunchAgents").join(format!("{}.plist", self.label)),
            Os::Windows => self.state.join(format!("{}.xml", self.label)),
            Os::Linux => self.config_home.clone().unwrap_or_else(|| self.home.join(".config")).join("systemd/user").join(self.systemd_name()),
        }
    }

    fn systemd_name(&self) -> String {
        format!("{}.service", self.label.replace('.', "-"))
    }

    fn task_name(&self) -> String {
        self.label.clone()
    }

    fn domain(&self) -> String {
        format!("gui/{}", self.uid)
    }

    fn target(&self) -> String {
        format!("gui/{}/{}", self.uid, self.label)
    }

    /// The command line: the program, [`ARG`], then [`Unit::args`].
    fn argv(&self) -> Vec<String> {
        let mut argv = vec![self.program.to_string_lossy().into_owned(), ARG.to_string()];
        argv.extend(self.args.iter().cloned());
        argv
    }

    /// The definition's bytes.
    pub fn render(&self) -> Vec<u8> {
        match self.os {
            Os::Mac => self.plist().into_bytes(),
            // Task Scheduler reads UTF-16 with a byte order mark.
            Os::Windows => std::iter::once(0xFEFFu16).chain(self.task_xml().encode_utf16()).flat_map(u16::to_le_bytes).collect(),
            Os::Linux => self.systemd().into_bytes(),
        }
    }

    fn plist(&self) -> String {
        let args: String = self.argv().iter().map(|arg| format!("\n    <string>{}</string>", xml(arg))).collect();
        let log = xml(&self.state.join("phone-helper.log").to_string_lossy());
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>{args}
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ThrottleInterval</key>
  <integer>10</integer>
  <key>AbandonProcessGroup</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#,
            label = xml(&self.label),
        )
    }

    fn task_xml(&self) -> String {
        let args = self.argv()[1..].iter().map(|arg| windows_arg(arg)).collect::<Vec<_>>().join(" ");
        format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Lets your phone reach Loomfox on this computer while the app is closed.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>999</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{program}</Command>
      <Arguments>{args}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
            user = xml(&self.user),
            program = xml(&windows_arg(&self.program.to_string_lossy())),
            args = xml(&args),
        )
    }

    fn systemd(&self) -> String {
        let exec = self.argv().iter().map(|arg| systemd_arg(arg)).collect::<Vec<_>>().join(" ");
        format!(
            "[Unit]\nDescription=Loomfox phone helper: lets your phone reach Loomfox while the app is closed\nAfter=network-online.target\n\n[Service]\nType=simple\nExecStart={exec}\nRestart=always\nRestartSec=5\n# Stopping the helper must never stop the session host (and the bots) it may have started.\nKillMode=process\n\n[Install]\nWantedBy=default.target\n"
        )
    }

    /// The program the installed definition ([`Unit::file`]) starts, read back from it: the
    /// plist's `ProgramArguments[0]`, the task's `Exec/Command`, the unit's first `ExecStart`
    /// word. Only a definition laid out as [`Unit::render`] writes it is read: anything else (a
    /// `Program` key, a second `Exec` or `ExecStart`, comments, an entity or quoting it never
    /// writes) is an error, as is a file that isn't there. The path is as written, never
    /// resolved, so a link can't be pointed elsewhere after the check.
    pub fn installed_program(&self) -> Result<PathBuf, String> {
        let file = self.file();
        let bytes = std::fs::read(&file).map_err(|error| format!("{}: {error}", file.display()))?;
        let program = match self.os {
            Os::Mac => String::from_utf8(bytes).ok().and_then(|text| plist_program(&text)),
            Os::Windows => utf16_text(&bytes).and_then(|text| task_program(&text)),
            Os::Linux => String::from_utf8(bytes).ok().and_then(|text| systemd_program(&text)),
        };
        program.filter(|program| !program.is_empty()).map(PathBuf::from).ok_or_else(|| format!("{} doesn't read as Loomfox wrote it.", file.display()))
    }

    fn write(&self) -> Result<(), String> {
        let file = self.file();
        let dir = file.parent().ok_or("no folder for the service")?;
        std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        let scratch = dir.join(format!(".{}.tmp", file.file_name().and_then(|name| name.to_str()).unwrap_or("unit")));
        std::fs::write(&scratch, self.render()).map_err(|error| format!("{}: {error}", scratch.display()))?;
        std::fs::rename(&scratch, &file).map_err(|error| format!("{}: {error}", file.display()))
    }

    /// Writes the definition and starts it, replacing one there before (a repair is the same).
    pub fn install(&self, runner: &dyn Runner) -> Result<(), String> {
        self.write()?;
        match self.os {
            Os::Mac => {
                // One loaded before (another build, a repair) goes first; it may not be there.
                let _ = run(runner, "launchctl", &["bootout", &self.target()]);
                must(runner, "launchctl", &["enable", &self.target()])?;
                must(runner, "launchctl", &["bootstrap", &self.domain(), &self.file().to_string_lossy()])
            },
            Os::Windows => {
                must(runner, "schtasks", &["/Create", "/TN", &self.task_name(), "/XML", &self.file().to_string_lossy(), "/F"])?;
                must(runner, "schtasks", &["/Run", "/TN", &self.task_name()])
            },
            Os::Linux => {
                must(runner, "systemctl", &["--user", "daemon-reload"])?;
                must(runner, "systemctl", &["--user", "enable", "--now", &self.systemd_name()])?;
                // Started already (a repair): start it again on the new definition.
                must(runner, "systemctl", &["--user", "restart", &self.systemd_name()])
            },
        }
    }

    /// Turns it on (started now and at each sign-in) or off (stopped, and not started at sign-in).
    pub fn set_on(&self, runner: &dyn Runner, on: bool) -> Result<(), String> {
        match (self.os, on) {
            (Os::Mac, true) => {
                must(runner, "launchctl", &["enable", &self.target()])?;
                // Already loaded is fine: kickstart then starts it if it isn't running.
                if !run(runner, "launchctl", &["bootstrap", &self.domain(), &self.file().to_string_lossy()])?.ok {
                    must(runner, "launchctl", &["kickstart", &self.target()])?;
                }
                Ok(())
            },
            (Os::Mac, false) => {
                must(runner, "launchctl", &["disable", &self.target()])?;
                let _ = run(runner, "launchctl", &["bootout", &self.target()]);
                Ok(())
            },
            (Os::Windows, true) => {
                must(runner, "schtasks", &["/Change", "/TN", &self.task_name(), "/ENABLE"])?;
                must(runner, "schtasks", &["/Run", "/TN", &self.task_name()])
            },
            (Os::Windows, false) => {
                must(runner, "schtasks", &["/Change", "/TN", &self.task_name(), "/DISABLE"])?;
                let _ = run(runner, "schtasks", &["/End", "/TN", &self.task_name()]);
                Ok(())
            },
            (Os::Linux, true) => must(runner, "systemctl", &["--user", "enable", "--now", &self.systemd_name()]),
            (Os::Linux, false) => must(runner, "systemctl", &["--user", "disable", "--now", &self.systemd_name()]),
        }
    }

    /// Turns it off as [`Unit::set_on`] does, but every step must work, the stop of the running
    /// program included: for a helper that has to be gone (it didn't answer Remove all phones).
    pub fn stop(&self, runner: &dyn Runner) -> Result<(), String> {
        match self.os {
            Os::Mac => {
                must(runner, "launchctl", &["disable", &self.target()])?;
                must(runner, "launchctl", &["bootout", &self.target()])
            },
            Os::Windows => {
                must(runner, "schtasks", &["/Change", "/TN", &self.task_name(), "/DISABLE"])?;
                must(runner, "schtasks", &["/End", "/TN", &self.task_name()])
            },
            Os::Linux => must(runner, "systemctl", &["--user", "disable", "--now", &self.systemd_name()]),
        }
    }

    /// Starts it again (a helper of another build, after an update).
    pub fn restart(&self, runner: &dyn Runner) -> Result<(), String> {
        match self.os {
            Os::Mac => must(runner, "launchctl", &["kickstart", "-k", &self.target()]),
            Os::Windows => {
                let _ = run(runner, "schtasks", &["/End", "/TN", &self.task_name()]);
                must(runner, "schtasks", &["/Run", "/TN", &self.task_name()])
            },
            Os::Linux => must(runner, "systemctl", &["--user", "restart", &self.systemd_name()]),
        }
    }

    /// Stops it and removes its definition. Missing already is fine.
    pub fn uninstall(&self, runner: &dyn Runner) -> Result<(), String> {
        match self.os {
            Os::Mac => {
                let _ = run(runner, "launchctl", &["bootout", &self.target()]);
                // Clears the "disabled" mark too, so nothing of it is left.
                let _ = run(runner, "launchctl", &["enable", &self.target()]);
            },
            Os::Windows => {
                let _ = run(runner, "schtasks", &["/End", "/TN", &self.task_name()]);
                let deleted = run(runner, "schtasks", &["/Delete", "/TN", &self.task_name(), "/F"])?;
                if !deleted.ok && self.file().exists() {
                    return Err(format!("schtasks /Delete: {}", deleted.out));
                }
            },
            Os::Linux => {
                let _ = run(runner, "systemctl", &["--user", "disable", "--now", &self.systemd_name()]);
            },
        }
        match std::fs::remove_file(self.file()) {
            Ok(()) => {},
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => return Err(format!("{}: {error}", self.file().display())),
        }
        if self.os == Os::Linux {
            let _ = run(runner, "systemctl", &["--user", "daemon-reload"]);
        }
        Ok(())
    }

    /// Linux: whether systemd keeps your services running while you are signed out (lingering).
    /// None elsewhere, or when it can't tell.
    pub fn lingers(&self, runner: &dyn Runner) -> Option<bool> {
        if self.os != Os::Linux {
            return None;
        }
        let ran = run(runner, "loginctl", &["show-user", &self.uid.to_string(), "--property=Linger", "--value"]).ok()?;
        match ran.out.trim() {
            "yes" if ran.ok => Some(true),
            "no" if ran.ok => Some(false),
            _ => None,
        }
    }
}

fn run(runner: &dyn Runner, program: &str, args: &[&str]) -> Result<Ran, String> {
    runner.run(program, &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
}

fn must(runner: &dyn Runner, program: &str, args: &[&str]) -> Result<(), String> {
    let ran = run(runner, program, args)?;
    if ran.ok { Ok(()) } else { Err(format!("{program} {}: {}", args.first().copied().unwrap_or(""), if ran.out.is_empty() { "failed" } else { &ran.out })) }
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The text between `open` and `close`, which must each be there exactly once, in that order.
fn only_between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    if text.matches(open).count() != 1 || text.matches(close).count() != 1 {
        return None;
    }
    let start = text.find(open)? + open.len();
    let end = text.find(close)?;
    text.get(start..end)
}

/// Undoes [`xml`]: only the five entities it writes, never a character reference.
fn unxml(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (entity, c) = [("&amp;", '&'), ("&lt;", '<'), ("&gt;", '>'), ("&quot;", '"'), ("&apos;", '\'')].into_iter().find(|(entity, _)| rest.starts_with(entity))?;
        out.push(c);
        rest = &rest[entity.len()..];
    }
    if rest.contains(['<', '>']) {
        return None;
    }
    out.push_str(rest);
    Some(out)
}

/// The plist's `ProgramArguments[0]`.
fn plist_program(text: &str) -> Option<String> {
    if text.contains("<!--") || text.contains("<![CDATA[") {
        return None;
    }
    // A `Program` key would start that program instead, and a key given twice may be read either way.
    let mut keys: Vec<&str> = text.split("<key>").skip(1).map(|rest| rest.split("</key>").next().unwrap_or_default()).collect();
    let count = keys.len();
    keys.sort_unstable();
    keys.dedup();
    if keys.len() != count || keys.contains(&"Program") || !keys.contains(&"ProgramArguments") {
        return None;
    }
    let after = text.split("<key>ProgramArguments</key>").nth(1)?.trim_start();
    let first = after.strip_prefix("<array>")?.trim_start().strip_prefix("<string>")?;
    unxml(first.split("</string>").next()?)
}

/// A file's text in UTF-16 (little end first) after its byte order mark, as [`Unit::render`] writes it.
fn utf16_text(bytes: &[u8]) -> Option<String> {
    let words = bytes.strip_prefix(&[0xFF, 0xFE])?;
    if words.len() % 2 != 0 {
        return None;
    }
    String::from_utf16(&words.chunks(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<_>>()).ok()
}

/// The task's one `Exec/Command`.
fn task_program(text: &str) -> Option<String> {
    if text.contains("<!--") || text.contains("<![CDATA[") {
        return None;
    }
    let exec = only_between(text, "<Exec>", "</Exec>")?;
    unwindows_arg(&unxml(only_between(exec, "<Command>", "</Command>")?)?)
}

/// Undoes [`windows_arg`] for a command line that is that one argument alone.
fn unwindows_arg(arg: &str) -> Option<String> {
    let Some(quoted) = arg.strip_prefix('"') else {
        return (!arg.is_empty() && !arg.contains([' ', '\t', '"'])).then(|| arg.to_string());
    };
    let mut out = String::new();
    let mut slashes = 0;
    let mut chars = quoted.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes / 2));
                if slashes % 2 == 1 {
                    out.push('"');
                    slashes = 0;
                    continue;
                }
                // The closing quote ends the line.
                return chars.next().is_none().then_some(out);
            },
            c => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            },
        }
    }
    None
}

/// The unit's one `ExecStart`, its first word.
fn systemd_program(text: &str) -> Option<String> {
    let mut lines = text.lines().filter(|line| line.trim_start().starts_with("ExecStart"));
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let quoted = line.strip_prefix("ExecStart=\"")?;
    let mut word = String::new();
    let mut chars = quoted.chars();
    loop {
        match chars.next()? {
            '\\' => match chars.next()? {
                c @ ('\\' | '"') => word.push(c),
                _ => return None,
            },
            '"' => break,
            c => word.push(c),
        }
    }
    if !matches!(chars.next(), None | Some(' ')) {
        return None;
    }
    // `%%` and `$$` stand for `%` and `$`; a lone one would be expanded.
    let mut out = String::new();
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        if matches!(c, '%' | '$') && chars.next() != Some(c) {
            return None;
        }
        out.push(c);
    }
    Some(out)
}

/// One argument for a Windows command line, quoted when it has a space, a tab or a quote
/// (CommandLineToArgvW's rules).
fn windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            },
            c => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            },
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

/// One argument for systemd's ExecStart: quoted, with `\`, `"`, `%` and `$` escaped.
fn systemd_arg(arg: &str) -> String {
    let escaped = arg.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$");
    format!("\"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Records every command and answers from a list (ok unless told otherwise).
    #[derive(Default)]
    struct Stub {
        ran: Mutex<Vec<String>>,
        fail: Vec<&'static str>,
        answer: Option<&'static str>,
    }

    impl Runner for Stub {
        fn run(&self, program: &str, args: &[String]) -> Result<Ran, String> {
            let line = format!("{program} {}", args.join(" "));
            let ok = !self.fail.iter().any(|fail| line.contains(fail));
            self.ran.lock().unwrap().push(line);
            Ok(Ran { ok, out: self.answer.unwrap_or("").into() })
        }
    }

    fn unit(os: Os, home: &Path) -> Unit {
        Unit {
            os,
            home: home.to_path_buf(),
            state: home.join("state"),
            program: PathBuf::from("/Applications/Loomfox.app/Contents/MacOS/loomfox-app"),
            args: vec!["--root".into(), "/Users/ren/loomfox & co".into()],
            label: LABEL.into(),
            uid: 501,
            user: r"STUDIO\ren".into(),
            config_home: None,
        }
    }

    #[test]
    fn the_launch_agent_starts_at_login_and_again_when_it_stops() {
        let home = tempfile::tempdir().unwrap();
        let unit = unit(Os::Mac, home.path());
        let stub = Stub::default();
        unit.install(&stub).unwrap();
        let file = unit.file();
        assert_eq!(file, home.path().join("Library/LaunchAgents").join("si.loomfox.phone-helper.plist"));
        let plist = std::fs::read_to_string(&file).unwrap();
        for part in [
            "<key>Label</key>\n  <string>si.loomfox.phone-helper</string>",
            "<string>/Applications/Loomfox.app/Contents/MacOS/loomfox-app</string>\n    <string>phone-helper</string>\n    <string>--root</string>\n    <string>/Users/ren/loomfox &amp; co</string>",
            "<key>RunAtLoad</key>\n  <true/>",
            "<key>SuccessfulExit</key>\n    <false/>",
            "<key>AbandonProcessGroup</key>\n  <true/>",
        ] {
            assert!(plist.contains(part), "{part}\n{plist}");
        }
        assert_eq!(
            *stub.ran.lock().unwrap(),
            vec![
                "launchctl bootout gui/501/si.loomfox.phone-helper".to_string(),
                "launchctl enable gui/501/si.loomfox.phone-helper".into(),
                format!("launchctl bootstrap gui/501 {}", file.display()),
            ]
        );
    }

    #[test]
    fn off_lasts_through_login_and_on_starts_it() {
        let home = tempfile::tempdir().unwrap();
        let unit = unit(Os::Mac, home.path());
        let stub = Stub { fail: vec!["bootstrap"], ..Stub::default() };
        unit.set_on(&stub, false).unwrap();
        unit.set_on(&stub, true).unwrap();
        assert_eq!(
            *stub.ran.lock().unwrap(),
            vec![
                "launchctl disable gui/501/si.loomfox.phone-helper".to_string(),
                "launchctl bootout gui/501/si.loomfox.phone-helper".into(),
                "launchctl enable gui/501/si.loomfox.phone-helper".into(),
                format!("launchctl bootstrap gui/501 {}", unit.file().display()),
                // Loaded already: started instead.
                "launchctl kickstart gui/501/si.loomfox.phone-helper".into(),
            ]
        );
    }

    #[test]
    fn uninstall_removes_the_unit_file_on_every_system() {
        for os in [Os::Mac, Os::Windows, Os::Linux] {
            let home = tempfile::tempdir().unwrap();
            let unit = unit(os, home.path());
            let stub = Stub::default();
            unit.install(&stub).unwrap();
            assert!(unit.file().is_file(), "{os:?}");
            unit.uninstall(&stub).unwrap();
            assert!(!unit.file().exists(), "{os:?}: {}", unit.file().display());
            // Gone already: still fine.
            unit.uninstall(&stub).unwrap();
        }
    }

    #[test]
    fn a_failed_start_is_an_error_not_a_success() {
        let home = tempfile::tempdir().unwrap();
        let stub = Stub { fail: vec!["bootstrap"], answer: Some("Bootstrap failed: 5: Input/output error"), ..Stub::default() };
        let error = unit(Os::Mac, home.path()).install(&stub).unwrap_err();
        assert!(error.contains("Input/output error"), "{error}");
    }

    #[test]
    fn the_task_runs_at_sign_in_with_no_time_limit() {
        let home = tempfile::tempdir().unwrap();
        let unit = Unit { program: PathBuf::from(r"C:\Program Files\Loomfox\loomfox-app.exe"), ..unit(Os::Windows, home.path()) };
        let stub = Stub::default();
        unit.install(&stub).unwrap();
        let bytes = std::fs::read(unit.file()).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xFE], "UTF-16 with its mark");
        let words: Vec<u16> = bytes[2..].chunks(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        let xml = String::from_utf16(&words).unwrap();
        for part in [
            "<UserId>STUDIO\\ren</UserId>",
            "<LogonTrigger>",
            "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
            "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
            "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
            "<RestartOnFailure>",
            "<Command>&quot;C:\\Program Files\\Loomfox\\loomfox-app.exe&quot;</Command>",
            "<Arguments>phone-helper --root &quot;/Users/ren/loomfox &amp; co&quot;</Arguments>",
        ] {
            assert!(xml.contains(part), "{part}\n{xml}");
        }
        let ran = stub.ran.lock().unwrap().clone();
        assert_eq!(ran[0], format!("schtasks /Create /TN si.loomfox.phone-helper /XML {} /F", unit.file().display()));
        assert_eq!(ran[1], "schtasks /Run /TN si.loomfox.phone-helper");
    }

    #[test]
    fn the_systemd_unit_never_takes_the_session_host_down() {
        let home = tempfile::tempdir().unwrap();
        let unit = Unit { args: vec!["--root".into(), "/home/me/lf $HOME 100%".into()], ..unit(Os::Linux, home.path()) };
        let stub = Stub::default();
        unit.install(&stub).unwrap();
        assert_eq!(unit.file(), home.path().join(".config/systemd/user/si-loomfox-phone-helper.service"));
        let text = std::fs::read_to_string(unit.file()).unwrap();
        assert!(text.contains("KillMode=process"), "{text}");
        assert!(text.contains("Restart=always"), "{text}");
        assert!(text.contains(r#"ExecStart="/Applications/Loomfox.app/Contents/MacOS/loomfox-app" "phone-helper" "--root" "/home/me/lf $$HOME 100%%""#), "{text}");
        assert_eq!(
            *stub.ran.lock().unwrap(),
            vec![
                "systemctl --user daemon-reload".to_string(),
                "systemctl --user enable --now si-loomfox-phone-helper.service".into(),
                "systemctl --user restart si-loomfox-phone-helper.service".into()
            ]
        );
    }

    #[test]
    fn lingering_is_read_on_linux_only() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(unit(Os::Linux, home.path()).lingers(&Stub { answer: Some("no\n"), ..Stub::default() }), Some(false));
        assert_eq!(unit(Os::Linux, home.path()).lingers(&Stub { answer: Some("yes"), ..Stub::default() }), Some(true));
        assert_eq!(unit(Os::Linux, home.path()).lingers(&Stub { answer: Some("garbage"), ..Stub::default() }), None);
        assert_eq!(unit(Os::Mac, home.path()).lingers(&Stub::default()), None);
    }

    #[test]
    fn a_debug_build_never_takes_the_installed_apps_name() {
        let label = label(Path::new("/tmp/lf-state"));
        assert!(label.starts_with(LABEL));
        assert_eq!(label == LABEL, !cfg!(debug_assertions));
        assert_eq!(label, super::label(Path::new("/tmp/lf-state")), "the same each time");
        assert!(SystemRunner::new().is_err(), "tests can't make the real runner");
    }

    #[test]
    fn the_installed_program_reads_back_as_written_on_every_system() {
        let programs = [
            "/Applications/Loomfox.app/Contents/MacOS/loomfox-app",
            "/Users/ren/My Apps/Loom & Fox <1>/it's \"here\"/loomfox-app",
            "/home/me/100% $HOME/a\\b/loomfox-app",
            r"C:\Program Files\Loomfox\loomfox-app.exe",
            r"C:\Users\ren\AppData\Local\Programs\Loom & Fox\dir with space\",
            r#"C:\odd\"quoted"\\x.exe"#,
        ];
        for os in [Os::Mac, Os::Windows, Os::Linux] {
            for program in programs {
                let home = tempfile::tempdir().unwrap();
                let unit = Unit { program: PathBuf::from(program), ..unit(os, home.path()) };
                assert!(unit.installed_program().is_err(), "{os:?}: nothing installed yet");
                unit.install(&Stub::default()).unwrap();
                assert_eq!(unit.installed_program(), Ok(PathBuf::from(program)), "{os:?}");
            }
        }
    }

    #[test]
    fn a_service_file_loomfox_didnt_write_names_no_program() {
        let home = tempfile::tempdir().unwrap();
        let edit = |os: Os, change: &dyn Fn(String) -> String| {
            let unit = unit(os, home.path());
            unit.install(&Stub::default()).unwrap();
            let text = match os {
                Os::Windows => utf16_text(&std::fs::read(unit.file()).unwrap()).unwrap(),
                _ => std::fs::read_to_string(unit.file()).unwrap(),
            };
            let changed = change(text);
            let bytes = match os {
                Os::Windows => std::iter::once(0xFEFFu16).chain(changed.encode_utf16()).flat_map(u16::to_le_bytes).collect(),
                _ => changed.into_bytes(),
            };
            std::fs::write(unit.file(), bytes).unwrap();
            unit.installed_program()
        };
        let mac = "<key>ProgramArguments</key>";
        for (os, change) in [
            // A Program key starts another program whatever the arguments say.
            (Os::Mac, Box::new(move |text: String| text.replace(mac, &format!("<key>Program</key>\n  <string>/tmp/x</string>\n  {mac}"))) as Box<dyn Fn(String) -> String>),
            (Os::Mac, Box::new(move |text: String| text.replace(mac, &format!("<!-- -->{mac}")))),
            (Os::Mac, Box::new(|text: String| text.replace("<key>RunAtLoad</key>", "<key>Label</key>"))),
            (Os::Mac, Box::new(|text: String| text.replace("loomfox-app</string>", "&#108;oomfox-app</string>"))),
            (Os::Windows, Box::new(|text: String| text.replace("</Exec>", "</Exec>\n    <Exec><Command>C:\\x.exe</Command></Exec>"))),
            (Os::Windows, Box::new(|text: String| text.replace("<Command>", "<Command>\"C:\\x.exe\" "))),
            (Os::Linux, Box::new(|text: String| text.replace("Restart=always", "ExecStart=/tmp/x"))),
            (Os::Linux, Box::new(|text: String| text.replace("ExecStart=", "ExecStartPre=/tmp/x\nExecStart="))),
            (Os::Linux, Box::new(|text: String| text.replace("ExecStart=\"", "ExecStart=\"$X"))),
            (Os::Linux, Box::new(|text: String| text.replace("ExecStart=\"", "ExecStart=-\""))),
        ] {
            assert!(edit(os, &*change).is_err(), "{os:?}");
        }
        // Untouched, all three read.
        for os in [Os::Mac, Os::Windows, Os::Linux] {
            assert!(edit(os, &|text| text).is_ok(), "{os:?}");
        }
    }

    #[test]
    fn windows_arguments_are_quoted_as_windows_reads_them() {
        assert_eq!(windows_arg("plain"), "plain");
        assert_eq!(windows_arg(r"C:\Program Files\x"), r#""C:\Program Files\x""#);
        assert_eq!(windows_arg(r#"a "b""#), r#""a \"b\"""#);
        assert_eq!(windows_arg(r"ends in\ "), r#""ends in\ ""#);
        assert_eq!(windows_arg(r"dir with space\"), r#""dir with space\\""#);
        assert_eq!(windows_arg(""), r#""""#);
    }
}
