//! The `loomfox-machine` program end to end: a stand-in Cloud, and a shell script standing in for
//! `loomfox` (`session-host` waits to be stopped; `--json agent list` answers with one session
//! whose status is read from a file the test writes). No real session host or agent runs.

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

    // Stands in for `loomfox`: `session-host` notes what it was started with and waits to be
    // stopped; `agent list` reports one Claude Code session in the status the test sets.
    let stub = dir.path().join("loomfox");
    std::fs::write(
        &stub,
        r#"#!/bin/sh
if [ "$1" = session-host ]; then
  env > "$HOME/host-env.txt"
  echo "$@" > "$HOME/host-args.txt"
  trap 'echo stopped > "$HOME/host-stopped.txt"; exit 0' TERM
  while :; do sleep 1; done
fi
env > "$HOME/list-env.txt"
printf '[{"session":1,"agent":"claude","status":"%s"}]' "$(cat "$HOME/status" 2>/dev/null || echo idle)"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(dir.path().join("etc")).unwrap();
    std::fs::write(dir.path().join("etc/enroll_code"), code()).unwrap();
    std::fs::set_permissions(dir.path().join("etc/enroll_code"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let data = dir.path().join("data");
    // Left on the disk by an earlier boot: a link where the Loomfox folder goes, pointing at a
    // file that isn't the agent user's to change. The agent must never change it through the link.
    std::fs::create_dir_all(data.join("home")).unwrap();
    let guarded = dir.path().join("guarded");
    std::fs::write(&guarded, "keep").unwrap();
    std::fs::set_permissions(&guarded, std::fs::Permissions::from_mode(0o640)).unwrap();
    std::os::unix::fs::symlink(&guarded, data.join("home/loomfox")).unwrap();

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
    // Nothing runs as the agent user before the machine is signed in and the code is gone.
    assert!(data.join("loomfox/machine/token").exists(), "signed in before the host started");
    assert!(!dir.path().join("etc/enroll_code").exists(), "the used code is deleted before the host started");
    assert!(std::fs::symlink_metadata(home.join("loomfox")).unwrap().file_type().is_symlink(), "the planted link is left alone");
    assert_eq!(std::fs::metadata(&guarded).unwrap().permissions().mode() & 0o777, 0o640, "its target is unchanged");
    assert_eq!(std::fs::read_to_string(&guarded).unwrap(), "keep");
    let beats = || paths.lock().unwrap().iter().filter(|p| *p == "/v1/cloud/computer/heartbeat").count();
    // Idle: the agent asks, and sends nothing.
    wait_for("a look at the sessions", Duration::from_secs(10), || home.join("list-env.txt").exists());
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(beats(), 0, "no heartbeat while nothing works");
    // Working: heartbeats go out.
    std::fs::write(home.join("status"), "working").unwrap();
    wait_for("a heartbeat", Duration::from_secs(10), || beats() > 0);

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
    let list_env = std::fs::read_to_string(home.join("list-env.txt")).unwrap();
    assert!(!list_env.contains(&code()) && !list_env.contains(&token()), "a secret reached `agent list`");
    assert!(list_env.lines().any(|line| line == format!("LOOMFOX_HOST_DIR={}", data.join("loomfox/host").display())));

    let mut stderr = String::new();
    agent.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    assert!(stderr.contains("enrolled as Cloud computer c-9"), "{stderr}");
    assert!(!stderr.contains(&code()) && !stderr.contains(&token()), "{stderr}");
}

/// `agent list` that never finishes: it leaves a sleeper holding its output open (and floods
/// first). The agent gives up on it, keeps going, and still stops promptly.
#[test]
fn a_session_list_that_never_ends_doesnt_hang_the_agent() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr().to_ip().unwrap());
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let answer = json!({ "token": token(), "computer_id": "c-9" });
            let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
        }
    });
    let stub = dir.path().join("loomfox");
    std::fs::write(
        &stub,
        r#"#!/bin/sh
if [ "$1" = session-host ]; then
  trap 'exit 0' TERM
  while :; do sleep 1; done
fi
echo list >> "$HOME/lists.txt"
head -c 300000 /dev/zero | tr '\0' a
sleep 1000 &
sleep 1000
"#,
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let data = dir.path().join("data");
    let mut agent = Command::new(env!("CARGO_BIN_EXE_loomfox-machine"))
        .env("LOOMFOX_API_URL", &url)
        .env("LOOMFOX_ENROLL_CODE_FILE", dir.path().join("etc/enroll_code"))
        .env("LOOMFOX_ENROLL_CODE", code())
        .env("LOOMFOX_DATA_DIR", &data)
        .env("LOOMFOX_BIN", &stub)
        .env("LOOMFOX_HEARTBEAT_SECS", "1")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let lists = data.join("home/lists.txt");
    // A first list hangs; within its limit (10 s) the agent gives up and asks again.
    wait_for("a second look at the sessions", Duration::from_secs(25), || {
        std::fs::read_to_string(&lists).is_ok_and(|text| text.lines().count() >= 2)
    });
    // SAFETY: a signal to our own child.
    unsafe { libc::kill(agent.id() as libc::pid_t, libc::SIGTERM) };
    let until = Instant::now() + Duration::from_secs(25);
    loop {
        if let Some(status) = agent.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            break;
        }
        assert!(Instant::now() < until, "the agent didn't stop");
        std::thread::sleep(Duration::from_millis(50));
    }
}
