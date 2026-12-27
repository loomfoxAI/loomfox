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
//! Every start registers the definition again first ([`Unit::register`], then [`Unit::start`]):
//! Loomfox never starts what the service manager already had loaded, so a job, task or drop-in
//! changed behind its back is replaced before Loomfox starts anything (the service manager can
//! still start what it holds by itself, at sign-in, until then). Loomfox installs, repairs and removes it; nobody types these. Every command goes through a
//! [`Runner`], so tests check them with a stand-in and never touch the system's services.

use std::path::{Path, PathBuf};

/// The service's name in release builds. A debug build adds a mark of its state folder, so a
/// build being worked on never replaces (or removes) the installed app's helper.
pub const LABEL: &str = "si.loomfox.phone-helper";

/// The argument the program is started with.
pub const ARG: &str = "phone-helper";

/// How long [`Unit::register`] waits for a macOS job whose `bootout` failed to be gone. A helper
/// that is stopping asks Tailscale one last time (up to 5 seconds) before it exits.
pub const GONE_WITHIN: std::time::Duration = std::time::Duration::from_secs(15);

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
        self.register(runner)?;
        self.start(runner)
    }

    /// Hands the service manager this definition, from [`Unit::program`], and leaves it stopped:
    /// whatever it held before (a loaded job, a task edited in place, a drop-in) is replaced, and
    /// a helper it runs is stopped. Every start Loomfox makes goes through this first, so it
    /// starts the program the caller checked, never what the service manager had loaded. On
    /// Linux, drop-ins outside your config folder and shared ones stay (see [`Unit::overrides`]).
    ///
    /// - macOS: the plist is written, then `bootout`, which may fail only when the job isn't
    ///   loaded (`launchctl print` says so within [`GONE_WITHIN`]).
    /// - Windows: `/End` (the task's `IgnoreNew` would keep a running one), then the XML is
    ///   written and `/Create /F` replaces the task.
    /// - Linux: the unit file is written, its drop-ins and overrides in your config folder are
    ///   deleted, then `daemon-reload`.
    pub fn register(&self, runner: &dyn Runner) -> Result<(), String> {
        self.register_within(runner, GONE_WITHIN)
    }

    fn register_within(&self, runner: &dyn Runner, gone_within: std::time::Duration) -> Result<(), String> {
        match self.os {
            Os::Mac => {
                self.write()?;
                if !run(runner, "launchctl", &["bootout", &self.target()])?.ok {
                    // Not loaded is fine; one still going away is waited for; one that stays is an error.
                    let deadline = std::time::Instant::now() + gone_within;
                    while run(runner, "launchctl", &["print", &self.target()])?.ok {
                        if std::time::Instant::now() >= deadline {
                            return Err(format!("launchctl bootout: {} is still loaded", self.label));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
                Ok(())
            },
            Os::Windows => {
                // Not running (or not there yet) is fine.
                let _ = run(runner, "schtasks", &["/End", "/TN", &self.task_name()]);
                self.write()?;
                must(runner, "schtasks", &["/Create", "/TN", &self.task_name(), "/XML", &self.file().to_string_lossy(), "/F"])
            },
            Os::Linux => {
                self.write()?;
                for path in self.overrides() {
                    let removed = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
                    match removed {
                        Ok(()) => {},
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
                        Err(error) => return Err(format!("{}: {error}", path.display())),
                    }
                }
                must(runner, "systemctl", &["--user", "daemon-reload"])
            },
        }
    }

    /// Linux: what systemd would read on top of (or instead of) [`Unit::file`] from your config
    /// folder: its drop-in folder, and `systemctl --user set-property`'s and `edit`'s overrides.
    /// A known limit: shared drop-ins (`service.d`, `si-.service.d`) could change it too, but
    /// they stay because they change other units; so do this unit's drop-ins outside your config
    /// folder (`~/.local/share/systemd/user`, `$XDG_RUNTIME_DIR/systemd/user` and
    /// `user.control`) and in system folders.
    fn overrides(&self) -> Vec<PathBuf> {
        let Some(user) = self.file().parent().map(Path::to_path_buf) else { return Vec::new() };
        let control = user.with_file_name("user.control");
        let name = self.systemd_name();
        vec![user.join(format!("{name}.d")), control.join(format!("{name}.d")), control.join(name)]
    }

    /// Starts the definition [`Unit::register`] just handed over: `enable` and `bootstrap`
    /// (macOS), `/Run` (Windows), `enable --now` and `restart` (Linux, so one already running
    /// starts again on it).
    pub fn start(&self, runner: &dyn Runner) -> Result<(), String> {
        match self.os {
            Os::Mac => {
                must(runner, "launchctl", &["enable", &self.target()])?;
                must(runner, "launchctl", &["bootstrap", &self.domain(), &self.file().to_string_lossy()])
            },
            Os::Windows => must(runner, "schtasks", &["/Run", "/TN", &self.task_name()]),
            Os::Linux => {
                must(runner, "systemctl", &["--user", "enable", "--now", &self.systemd_name()])?;
                must(runner, "systemctl", &["--user", "restart", &self.systemd_name()])
            },
        }
    }

    /// Turns it off: stopped, and not started at sign-in. Only the stop of the running program
    /// may fail ([`Unit::stop`] needs that too).
    pub fn turn_off(&self, runner: &dyn Runner) -> Result<(), String> {
        match self.os {
            Os::Mac => {
                must(runner, "launchctl", &["disable", &self.target()])?;
                let _ = run(runner, "launchctl", &["bootout", &self.target()]);
                Ok(())
            },
            Os::Windows => {
                must(runner, "schtasks", &["/Change", "/TN", &self.task_name(), "/DISABLE"])?;
                let _ = run(runner, "schtasks", &["/End", "/TN", &self.task_name()]);
                Ok(())
            },
            Os::Linux => must(runner, "systemctl", &["--user", "disable", "--now", &self.systemd_name()]),
        }
    }

    /// Turns it off as [`Unit::turn_off`] does, but every step must work, the stop of the running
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
    fn off_lasts_through_login() {
        let home = tempfile::tempdir().unwrap();
        let unit = unit(Os::Mac, home.path());
        let stub = Stub { fail: vec!["bootout"], ..Stub::default() };
        unit.turn_off(&stub).unwrap();
        assert_eq!(*stub.ran.lock().unwrap(), vec!["launchctl disable gui/501/si.loomfox.phone-helper".to_string(), "launchctl bootout gui/501/si.loomfox.phone-helper".into()]);
    }

    /// A bootout that fails is fine only when the job isn't loaded: one still loaded after the
    /// wait is an error, and nothing is started.
    #[test]
    fn a_job_that_stays_loaded_is_never_registered_over() {
        let home = tempfile::tempdir().unwrap();
        let unit = unit(Os::Mac, home.path());
        let gone = Stub { fail: vec!["bootout", "print"], ..Stub::default() };
        unit.register_within(&gone, std::time::Duration::ZERO).unwrap();
        assert_eq!(*gone.ran.lock().unwrap(), vec!["launchctl bootout gui/501/si.loomfox.phone-helper".to_string(), "launchctl print gui/501/si.loomfox.phone-helper".into()]);
        let stays = Stub { fail: vec!["bootout"], ..Stub::default() };
        let error = unit.register_within(&stays, std::time::Duration::from_millis(250)).unwrap_err();
        assert!(error.contains("still loaded"), "{error}");
        assert!(!stays.ran.lock().unwrap().iter().any(|line| line.contains("bootstrap") || line.contains("enable")));
    }

    /// Linux: the unit's drop-ins and overrides in your config folder are deleted before the
    /// reload, so systemd reads only the unit Loomfox wrote. Shared drop-ins are left alone.
    #[test]
    fn a_drop_in_never_changes_what_the_unit_starts() {
        let home = tempfile::tempdir().unwrap();
        let unit = unit(Os::Linux, home.path());
        let user = home.path().join(".config/systemd/user");
        let control = home.path().join(".config/systemd/user.control");
        let made = [user.join("si-loomfox-phone-helper.service.d"), control.join("si-loomfox-phone-helper.service.d")];
        for dir in &made {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("override.conf"), "[Service]\nExecStart=\nExecStart=/tmp/x\n").unwrap();
        }
        std::fs::write(control.join("si-loomfox-phone-helper.service"), "[Service]\nExecStart=/tmp/x\n").unwrap();
        let shared = user.join("service.d");
        std::fs::create_dir_all(&shared).unwrap();
        let stub = Stub::default();
        unit.register(&stub).unwrap();
        for dir in &made {
            assert!(!dir.exists(), "{}", dir.display());
        }
        assert!(!control.join("si-loomfox-phone-helper.service").exists());
        assert!(shared.is_dir(), "another unit's drop-ins stay");
        assert_eq!(*stub.ran.lock().unwrap(), vec!["systemctl --user daemon-reload".to_string()]);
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
        assert_eq!(
            *stub.ran.lock().unwrap(),
            vec![
                "schtasks /End /TN si.loomfox.phone-helper".to_string(),
                format!("schtasks /Create /TN si.loomfox.phone-helper /XML {} /F", unit.file().display()),
                "schtasks /Run /TN si.loomfox.phone-helper".into(),
            ]
        );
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
    fn windows_arguments_are_quoted_as_windows_reads_them() {
        assert_eq!(windows_arg("plain"), "plain");
        assert_eq!(windows_arg(r"C:\Program Files\x"), r#""C:\Program Files\x""#);
        assert_eq!(windows_arg(r#"a "b""#), r#""a \"b\"""#);
        assert_eq!(windows_arg(r"ends in\ "), r#""ends in\ ""#);
        assert_eq!(windows_arg(r"dir with space\"), r#""dir with space\\""#);
        assert_eq!(windows_arg(""), r#""""#);
    }
}
