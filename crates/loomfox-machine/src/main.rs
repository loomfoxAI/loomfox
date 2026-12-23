//! `loomfox-machine`: the Cloud computer's entrypoint. See the library for what it does.
//!
//! At boot, in order:
//!
//! 1. Reads its settings (`LOOMFOX_API_URL`, the code's file or `LOOMFOX_ENROLL_CODE` with
//!    `FLY_MACHINE_ID`, `LOOMFOX_DATA_DIR`).
//! 2. Makes the folders on the persistent disk: its own (root's alone, for the sign-in), and the
//!    home folder, Loomfox folder, state folder and session host folder, given to the agent
//!    user (`LOOMFOX_MACHINE_UID`/`LOOMFOX_MACHINE_GID`) when it runs as root.
//! 3. Starts `loomfox session-host` as that user, with only the variables it needs (never the
//!    code), and starts it again whenever it ends.
//! 4. Signs in ([`loomfox_machine::Machine::sign_in`]).
//! 5. Every heartbeat period: while a session runs, sends a heartbeat; after a 401 drops the
//!    sign-in and signs in again.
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
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitCode};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use loomfox_core::platform::{catch_stop, stop_requested};
    use loomfox_machine::{Beat, Config, Machine, disk_used_gb, has_live_child, private_dir, sleep_unless};

    /// How long the session host stays up with nothing running: as good as forever. Cloud puts
    /// the computer to sleep, not the host.
    const HOST_IDLE_SECS: &str = "315360000";
    /// The least time between two starts of the session host.
    const HOST_RESTART: Duration = Duration::from_secs(5);
    /// How long the session host gets to end its sessions after SIGTERM.
    const HOST_STOP_GRACE: Duration = Duration::from_secs(20);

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
        let host_pid = Arc::new(AtomicU32::new(0));
        let supervisor = {
            let config = config.clone();
            let host_pid = host_pid.clone();
            std::thread::spawn(move || supervise(&config, user, &host_pid))
        };
        let machine = Machine::new(config, log);
        let mut token = machine.sign_in(&stop);
        let mut not_usable = false;
        while !stop() {
            if !sleep_unless(machine.config.heartbeat_every, &stop) {
                break;
            }
            let Some(signed_in) = &token else { break };
            let pid = host_pid.load(Ordering::SeqCst);
            if pid == 0 || !busy(&machine.config, pid) {
                continue;
            }
            match machine.heartbeat(signed_in, disk_used_gb(&machine.config.data)) {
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

    /// Whether a session runs: the session host has a live child (its sessions' programs).
    fn busy(config: &Config, host: u32) -> bool {
        if cfg!(target_os = "linux") {
            return has_live_child(Path::new("/proc"), host);
        }
        // Elsewhere (a developer's machine), the host is ours: ask it.
        loomfox_host::client::Host::connect(&config.host_dir())
            .and_then(|host| {
                let list = host.list();
                host.close();
                list
            })
            .is_ok_and(|sessions| sessions.iter().any(|session| session.exited.is_none()))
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

    fn prepare(config: &Config, user: Option<(u32, u32)>) -> std::io::Result<()> {
        private_dir(&config.machine_dir())?;
        for dir in [config.home(), config.root(), config.state_dir(), config.host_dir()] {
            std::fs::create_dir_all(&dir)?;
            if let Some((uid, gid)) = user {
                std::os::unix::fs::chown(&dir, Some(uid), Some(gid))?;
            }
        }
        private_dir(&config.home())?;
        private_dir(&config.host_dir())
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

    fn start_host(config: &Config, user: Option<(u32, u32)>) -> std::io::Result<Child> {
        let mut command = Command::new(loomfox_bin());
        command.arg("session-host").env_clear();
        // Only what the host and its agents need: never the enrollment code or the sign-in.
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
        command.spawn()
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
