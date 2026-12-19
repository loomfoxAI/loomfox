//! Typing echo under a flood: eight programs each print 32 MiB as fast as they can while you
//! type into a ninth shell, through the real session host (its own process) and the app's
//! terminal pipeline (lanes, parser, grid). See bench/README.md.
//!
//! ```sh
//! cargo build --release -p loomfox-host --example echo_flood
//! target/release/examples/echo_flood 5   # rounds
//! ```
//!
//! Prints one CSV row per probe on stdout (`side,round,probe,active_floods,echo_ms`), and on
//! stderr how long each round's floods took and each process's peak memory footprint.

#[cfg(unix)]
fn main() {
    bench::main();
}

#[cfg(not(unix))]
fn main() {
    eprintln!("echo_flood runs on macOS and Linux");
}

#[cfg(unix)]
mod bench {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use loomfox_host::client::Host;
    use loomfox_host::server;
    use loomfox_term::{GridSize, SpawnSpec, TermEvent, Terminal};
    use serde_json::json;

    const FLOODS: usize = 8;
    /// What each flood prints: 32 MiB of a build log with colours and bold, as in the host's
    /// live flood test. bench/echo-flood/echo-flood.js runs the same line.
    const FLOOD: &str = "yes 'compiling loomfox \x1b[32mok\x1b[0m \x1b[1mcrate\x1b[22m done' | head -c 33554432";
    /// The shell typed into: the terminal shows only what `cat` prints back.
    const SHELL: &str = "stty -echo; cat";
    /// Pause between probes, so the shell is not typed into nonstop.
    const GAP: Duration = Duration::from_millis(20);

    pub fn main() {
        let mut args = std::env::args().skip(1);
        if let Some("host") = args.next().as_deref() {
            let dir = PathBuf::from(args.next().expect("echo_flood host <dir>"));
            server::run(&dir).expect("the session host stopped");
            return;
        }
        let rounds: usize = std::env::args().nth(1).and_then(|n| n.parse().ok()).unwrap_or(5);

        // Socket paths are limited to 104 bytes, so the host's folder is short.
        let tmp = tempfile::Builder::new().prefix("lfe").tempdir_in("/tmp").unwrap();
        let dir = tmp.path().join("h");
        let mut host = Command::new(std::env::current_exe().unwrap())
            .arg("host")
            .arg(&dir)
            .stdin(Stdio::null())
            .spawn()
            .expect("start the session host");
        wait_for_socket(&dir);
        let app = Host::connect(&dir).expect("connect to the session host");

        let (shell, _) = app.spawn(&sh(SHELL), GridSize::default(), json!({})).unwrap();
        std::thread::sleep(Duration::from_millis(300));

        println!("side,round,probe,active_floods,echo_ms");
        for round in 0..rounds {
            let mut floods: Vec<Terminal> = (0..FLOODS)
                .map(|_| app.spawn(&sh(FLOOD), GridSize::default(), json!({})).unwrap().0)
                .collect();
            let started = Instant::now();
            let mut probe = 0;
            loop {
                // A flood is over once its exit has come through its lane, after its last output.
                for flood in &mut floods {
                    flood.poll();
                }
                let active = floods.iter().filter(|flood| flood.exit().is_none()).count();
                if active == 0 {
                    break;
                }
                let echo = echo(&shell, &format!("r{round}p{probe}z"));
                println!("loomfox,{round},{probe},{active},{:.3}", echo.as_secs_f64() * 1000.0);
                probe += 1;
                std::thread::sleep(GAP);
            }
            eprintln!("round {round}: floods done in {:.2} s", started.elapsed().as_secs_f64());
            for flood in &floods {
                flood.kill();
            }
            std::thread::sleep(Duration::from_secs(1));
        }

        eprintln!("peak_footprint_mb app={:.1} host={:.1}", peak_mb(std::process::id()), peak_mb(host.id()));
        shell.kill();
        let _ = host.kill();
        let _ = host.wait();
    }

    /// Time from writing `token` and Enter into `shell` to `token` being in its parsed grid.
    fn echo(shell: &Terminal, token: &str) -> Duration {
        let events = shell.events();
        while events.try_recv().is_ok() {}
        let sent = Instant::now();
        shell.write(format!("{token}\r").into_bytes());
        loop {
            match events.recv_blocking() {
                Ok(TermEvent::Wakeup) if shell.snapshot().text().contains(token) => return sent.elapsed(),
                Ok(_) => {},
                Err(_) => panic!("the shell's terminal went away"),
            }
        }
    }

    fn sh(script: &str) -> SpawnSpec {
        SpawnSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            ..Default::default()
        }
    }

    fn wait_for_socket(dir: &Path) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !dir.join("host.sock").exists() {
            assert!(Instant::now() < deadline, "the session host never listened");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The process's peak physical footprint so far, in MiB: what `/usr/bin/time -l` reports
    /// as "peak memory footprint".
    #[cfg(target_os = "macos")]
    fn peak_mb(pid: u32) -> f64 {
        // SAFETY: rusage_info_v4 is plain data; proc_pid_rusage fills it for the V4 flavour.
        let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let buffer = (&mut info as *mut libc::rusage_info_v4).cast();
        // SAFETY: `buffer` points at a rusage_info_v4 that lives across the call.
        if unsafe { libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V4, buffer) } != 0 {
            return f64::NAN;
        }
        info.ri_lifetime_max_phys_footprint as f64 / 1_048_576.0
    }

    #[cfg(not(target_os = "macos"))]
    fn peak_mb(_pid: u32) -> f64 {
        f64::NAN
    }
}
