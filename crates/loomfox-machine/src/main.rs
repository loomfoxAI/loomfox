//! `loomfox-machine`: the Cloud computer's entrypoint. See the library for what it does.
//!
//! At boot, in order:
//!
//! 1. Reads its settings (`LOOMFOX_API_URL`, the code's file or `LOOMFOX_ENROLL_CODE` with
//!    `FLY_MACHINE_ID`, `LOOMFOX_DATA_DIR`).
//! 2. Makes the folders on the persistent disk: its own (root's alone, for the sign-in), and the
//!    home folder, Loomfox folder, state folder and session host folder, given to the agent
//!    user (`LOOMFOX_MACHINE_UID`/`LOOMFOX_MACHINE_GID`) when it runs as root.
//! 3. Signs in ([`loomfox_machine::Machine::sign_in`]); the used code file is gone after.
//! 4. Starts `loomfox session-host` as that user, with only the variables it needs (never the
//!    code), and starts it again whenever it ends.
//! 5. Every heartbeat period: looks at the CPU and memory counters, and while a session is at
//!    work (`loomfox --json agent list` shows one working), sends a heartbeat with them; after a
//!    401 drops the sign-in and signs in again.
//! 6. On SIGTERM, SIGINT or SIGHUP, stops the session host (its sessions end tidily) and exits.

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    unix::main()
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("loomfox-machine: runs only on a Cloud computer (Linux)");
    std::process::ExitCode::FAILURE
}

#[cfg(unix)]
mod unix {
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Child, Command, ExitCode};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use loomfox_core::platform::{catch_stop, stop_requested};
    use loomfox_machine::{Beat, Config, Machine, any_working, disk_used_gb, load, own_dir, run_bounded, sleep_unless};

    /// How long the session host stays up with nothing running: as good as forever. Cloud puts
    /// the computer to sleep, not the host.
    const HOST_IDLE_SECS: &str = "315360000";
    /// The least time between two starts of the session host.
    const HOST_RESTART: Duration = Duration::from_secs(5);
    /// How long the session host gets to end its sessions after SIGTERM.
    const HOST_STOP_GRACE: Duration = Duration::from_secs(20);
    /// How long `loomfox agent list` may take.
    const LIST_LIMIT: Duration = Duration::from_secs(10);

    fn log(line: &str) {
        eprintln!("loomfox-machine: {line}");
    }

    fn stop() -> bool {
        stop_requested()
    }

    pub fn main() -> ExitCode {
        catch_stop();
        let config = match Config::from_env(|name| std::env::var(name).ok()) {
            Ok(config) => config,
            Err(error) => {
                log(&error);
                return ExitCode::FAILURE;
            },
        };
        let user = agent_user();
        if let Err(error) = prepare(&config, user) {
            log(&format!("could not prepare {}: {error}", config.data.display()));
            return ExitCode::FAILURE;
        }
        // Signed in, and the used code deleted, before anything runs as the agent user.
        let machine = Machine::new(config.clone(), log);
        let mut token = machine.sign_in(&stop);
        if token.is_none() {
            return ExitCode::SUCCESS;
        }
        let host_pid = Arc::new(AtomicU32::new(0));
        let supervisor = {
            let config = config.clone();
            let host_pid = host_pid.clone();
            std::thread::spawn(move || supervise(&config, user, &host_pid))
        };
        let mut not_usable = false;
        let mut meter = load::Meter::default();
        while !stop() {
            if !sleep_unless(machine.config.heartbeat_every, &stop) {
                break;
            }
            // Looked at on every tick, so a beat's CPU share covers only the last tick.
            let load = meter.load(load::look(), Instant::now());
            let Some(signed_in) = &token else { break };
            if host_pid.load(Ordering::SeqCst) == 0 || !busy(&machine.config, user) {
                continue;
            }
            match machine.heartbeat(signed_in, disk_used_gb(&machine.config.data), load) {
                Beat::Ok => not_usable = false,
                Beat::NotUsable => {
                    if !not_usable {
                        log("Cloud says this computer can't work right now");
                    }
                    not_usable = true;
                },
                Beat::SignedOut => {
                    log("the sign-in was revoked; signing in again");
                    machine.drop_token();
                    token = machine.sign_in(&stop);
                },
                Beat::Failed(why) => log(&format!("heartbeat failed ({why})")),
            }
        }
        let _ = supervisor.join();
        ExitCode::SUCCESS
    }

    /// Whether a session is at work ([`any_working`]), from `loomfox --json agent list` run as
    /// the agent user: the host only answers its own user, and the command never starts one.
    fn busy(config: &Config, user: Option<(u32, u32)>) -> bool {
        let mut list = loomfox(config, user);
        list.args(["--json", "agent", "list"]);
        run_bounded(list, LIST_LIMIT, &stop)
            .and_then(|out| serde_json::from_str(&out).ok())
            .is_some_and(|sessions| any_working(&sessions))
    }

    /// The user the session host and the agents run as, when this runs as root.
    fn agent_user() -> Option<(u32, u32)> {
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            return None;
        }
        let id = |name: &str| std::env::var(name).ok().and_then(|v| v.trim().parse::<u32>().ok()).filter(|&id| id != 0);
        Some((id("LOOMFOX_MACHINE_UID")?, id("LOOMFOX_MACHINE_GID")?))
    }

    /// The folders on the disk. As root, only folders whose parent is root's alone are made or
    /// changed here ([`own_dir`], never through a link): the agent user owns what is inside its
    /// home, so the Loomfox folder in it is made by the agent user itself ([`loomfox`]).
    fn prepare(config: &Config, user: Option<(u32, u32)>) -> std::io::Result<()> {
        std::fs::create_dir_all(&config.data)?;
        let loomfox = own_dir(&config.data, "loomfox", None, 0o755)?;
        own_dir(&loomfox, "machine", None, 0o700)?;
        own_dir(&config.data, "home", user, 0o700)?;
        own_dir(&loomfox, "state", user, 0o700)?;
        own_dir(&loomfox, "host", user, 0o700)?;
        // As root: name the state folder where Loomfox's release builds take it from
        // (`loomfox_core::platform::SYSTEM_STATE_FILE`), as only root can, so the host and every
        // command in its sessions use this one, never one a process's environment names.
        // Beside `/etc/loomfox`, which stays root's alone (the enrollment code).
        // Without it, Loomfox falls back to the agent user's own home, so it is said, not fatal.
        if user.is_some()
            && let Err(error) = name_state_dir(config)
        {
            log(&format!("couldn't name the state folder in {}: {error}", loomfox_core::platform::SYSTEM_STATE_FILE));
        }
        Ok(())
    }

    fn name_state_dir(config: &Config) -> std::io::Result<()> {
        let file = std::path::Path::new(loomfox_core::platform::SYSTEM_STATE_FILE);
        let dir = file.parent().unwrap_or(std::path::Path::new("/"));
        let next = dir.join(".loomfox-state-dir.next");
        let _ = std::fs::remove_file(&next);
        std::fs::write(&next, format!("{}\n", config.state_dir().display()))?;
        std::fs::set_permissions(&next, std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
        std::fs::rename(&next, file)
    }

    /// The `loomfox` program: `LOOMFOX_BIN`, else next to this one, else on PATH.
    fn loomfox_bin() -> PathBuf {
        if let Some(bin) = std::env::var_os("LOOMFOX_BIN").filter(|bin| !bin.is_empty()) {
            return bin.into();
        }
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("loomfox")))
            .filter(|bin| bin.is_file())
            .unwrap_or_else(|| "loomfox".into())
    }

    /// `loomfox`, as the agent user with only what it needs: never the enrollment code or the
    /// sign-in.
    fn loomfox(config: &Config, user: Option<(u32, u32)>) -> Command {
        let mut command = Command::new(loomfox_bin());
        command.env_clear();
        for name in ["PATH", "LANG", "LC_ALL", "TZ", "TERM"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("HOME", config.home())
            .env("SHELL", "/bin/bash")
            .env("LOOMFOX_ROOT", config.root())
            .env("LOOMFOX_STATE_DIR", config.state_dir())
            .env("LOOMFOX_HOST_DIR", config.host_dir())
            .env("LOOMFOX_HOST_IDLE_SECS", HOST_IDLE_SECS)
            .current_dir(config.home());
        if let Some(name) = std::env::var_os("LOOMFOX_MACHINE_USER") {
            command.env("USER", &name).env("LOGNAME", &name);
        }
        if let Some((uid, gid)) = user {
            command.uid(uid).gid(gid);
        }
        // The Loomfox folder inside the agent's home, made as the agent user: std runs this
        // after it has changed to that user (and to the home folder), just before exec.
        let root = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(config.root().as_os_str())).ok();
        // SAFETY: only mkdir, which is async-signal-safe, on a string made before the fork.
        unsafe {
            command.pre_exec(move || {
                if let Some(root) = &root {
                    libc::mkdir(root.as_ptr(), 0o755);
                }
                Ok(())
            });
        }
        command
    }

    fn start_host(config: &Config, user: Option<(u32, u32)>) -> std::io::Result<Child> {
        loomfox(config, user).arg("session-host").spawn()
    }

    /// Keeps the session host running until stop, then stops it.
    fn supervise(config: &Config, user: Option<(u32, u32)>, pid: &AtomicU32) {
        let mut host: Option<Child> = None;
        let mut last_start: Option<Instant> = None;
        while !stop() {
            if let Some(child) = &mut host
                && let Ok(Some(status)) = child.try_wait()
            {
                log(&format!("the session host ended ({status}); starting it again"));
                host = None;
                pid.store(0, Ordering::SeqCst);
            }
            if host.is_none() && last_start.is_none_or(|at| at.elapsed() >= HOST_RESTART) {
                last_start = Some(Instant::now());
                match start_host(config, user) {
                    Ok(child) => {
                        pid.store(child.id(), Ordering::SeqCst);
                        host = Some(child);
                    },
                    Err(error) => log(&format!("could not start the session host: {error}")),
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let Some(mut child) = host else { return };
        // SAFETY: kill only sends a signal to our own child, which we have not reaped.
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
        let until = Instant::now() + HOST_STOP_GRACE;
        while Instant::now() < until {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn isolated() {
        loomfox_testenv::assert_isolated();
    }
}
