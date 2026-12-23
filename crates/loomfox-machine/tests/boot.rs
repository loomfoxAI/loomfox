//! The `loomfox-machine` program end to end: a stand-in Cloud, and a stand-in for
//! `loomfox session-host` (a shell script with one child process, like a host with one session
//! running). No real session host or agent runs.

#![cfg(unix)]

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

fn code() -> String {
    format!("lfxe_{}", "q".repeat(43))
}

fn token() -> String {
    format!("lfx_{}", "w".repeat(43))
}

fn wait_for(what: &str, limit: Duration, done: impl Fn() -> bool) {
    let until = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn isolated() {
    loomfox_testenv::assert_isolated();
}

#[test]
fn boots_enrolls_runs_the_host_and_stops_tidily() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let paths = Arc::new(Mutex::new(Vec::<String>::new()));
    {
        let paths = paths.clone();
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                paths.lock().unwrap().push(request.url().to_string());
                let answer = match request.url() {
                    "/v1/cloud/computer/enroll" if body.contains(&code()) => json!({ "token": token(), "computer_id": "c-9" }),
                    _ => json!({}),
                };
                let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
            }
        });
    }

    // Stands in for `loomfox session-host`: notes what it was started with, then keeps one
    // child running until it is told to stop.
    let stub = dir.path().join("loomfox");
    std::fs::write(
        &stub,
        "#!/bin/sh\nenv > \"$HOME/host-env.txt\"\necho \"$@\" > \"$HOME/host-args.txt\"\nsleep 600 &\nchild=$!\ntrap 'kill $child; echo stopped > \"$HOME/host-stopped.txt\"; exit 0' TERM\nwait $child\n",
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(dir.path().join("etc")).unwrap();
    std::fs::write(dir.path().join("etc/enroll_code"), code()).unwrap();
    let data = dir.path().join("data");

    let mut agent = Command::new(env!("CARGO_BIN_EXE_loomfox-machine"))
        .env("LOOMFOX_API_URL", &url)
        .env("LOOMFOX_ENROLL_CODE_FILE", dir.path().join("etc/enroll_code"))
        .env("LOOMFOX_DATA_DIR", &data)
        .env("LOOMFOX_BIN", &stub)
        .env("LOOMFOX_HEARTBEAT_SECS", "1")
        .env("LOOMFOX_ENROLL_CODE", code())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let home = data.join("home");
    wait_for("the session host to start", Duration::from_secs(10), || home.join("host-env.txt").exists());
    wait_for("the sign-in", Duration::from_secs(10), || data.join("loomfox/machine/token").exists());
    assert!(!dir.path().join("etc/enroll_code").exists(), "the used code is deleted");
    if cfg!(target_os = "linux") {
        // The stand-in host has a live child: a session runs, so heartbeats go out.
        wait_for("a heartbeat", Duration::from_secs(10), || paths.lock().unwrap().iter().any(|p| p == "/v1/cloud/computer/heartbeat"));
    }

    // SAFETY: a signal to our own child.
    unsafe { libc::kill(agent.id() as libc::pid_t, libc::SIGTERM) };
    let until = Instant::now() + Duration::from_secs(25);
    let status = loop {
        if let Some(status) = agent.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < until, "the agent didn't stop");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
    assert!(home.join("host-stopped.txt").exists(), "the session host was stopped first");

    let env = std::fs::read_to_string(home.join("host-env.txt")).unwrap();
    assert_eq!(std::fs::read_to_string(home.join("host-args.txt")).unwrap().trim(), "session-host");
    for wanted in [
        format!("HOME={}", home.display()),
        format!("LOOMFOX_ROOT={}", home.join("loomfox").display()),
        format!("LOOMFOX_STATE_DIR={}", data.join("loomfox/state").display()),
        format!("LOOMFOX_HOST_DIR={}", data.join("loomfox/host").display()),
    ] {
        assert!(env.lines().any(|line| line == wanted), "{wanted} not in the host's environment:\n{env}");
    }
    assert!(!env.contains(&code()) && !env.contains(&token()), "a secret reached the host:\n{env}");
    assert!(!env.contains("LOOMFOX_ENROLL_CODE") && !env.contains("LOOMFOX_API_URL"), "{env}");

    let mut stderr = String::new();
    agent.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    assert!(stderr.contains("enrolled as Cloud computer c-9"), "{stderr}");
    assert!(!stderr.contains(&code()) && !stderr.contains(&token()), "{stderr}");
}
