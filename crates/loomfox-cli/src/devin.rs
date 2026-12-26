//! `loomfox devin`: the Devin API key, and `run`, the Devin cloud worker: it starts a session in
//! Devin's cloud and follows it in the tab ([`loomfox_agents::devin_cloud`]).

use std::collections::HashSet;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use loomfox_agents::SessionStatus;
use loomfox_agents::devin_cloud::{self, Client, Curl, Event, Watch};
use loomfox_agents::session::{self, SessionEvent};
use loomfox_core::devin_cloud::{self as key, KeySource};
use serde_json::json;

use crate::cli::DevinCommand;
use crate::context::Global;
use crate::{Out, Result};

/// How often a running session is read.
const POLL: Duration = Duration::from_secs(10);

const NO_KEY: &str = "No Devin API key. Add one in Agent settings › Devin cloud, or run `loomfox devin login`.";

pub fn devin(global: &Global, command: DevinCommand) -> Result<Out> {
    match command {
        DevinCommand::Login => login(),
        DevinCommand::Logout => {
            key::forget_api_key()?;
            Ok(Out::new("Forgot the saved Devin API key.", json!({ "saved": false })))
        },
        DevinCommand::Status => status(),
        DevinCommand::Run { prompt } => run(global, prompt),
    }
}

fn connect(api_key: &str) -> Result<Client<Curl>> {
    Ok(Client::connect(Curl, &devin_cloud::api_base(), api_key, key::org_override())?)
}

fn login() -> Result<Out> {
    let stdin = std::io::stdin();
    // A terminal would show the key, and other bots can read a Loomfox tab's screen.
    if stdin.is_terminal() {
        return Err("Pipe the key in (`loomfox devin login < file`), or paste it in Agent settings › Devin cloud.".into());
    }
    let mut line = String::new();
    stdin.lock().read_line(&mut line).map_err(|error| error.to_string())?;
    let api_key = key::check_key(&line)?;
    let client = connect(&api_key)?;
    key::save_api_key(&api_key)?;
    Ok(Out::new(
        format!("Saved. Devin cloud bots start sessions in {}.", client.org),
        json!({ "saved": true, "org": client.org }),
    ))
}

fn status() -> Result<Out> {
    let Some((api_key, source)) = key::api_key()? else {
        return Ok(Out::new(NO_KEY, json!({ "key": null })));
    };
    let from = match source {
        KeySource::Environment => "DEVIN_API_KEY",
        KeySource::Saved => "the Keychain",
    };
    let client = connect(&api_key)?;
    Ok(Out::new(
        format!("The Devin API key from {from} works; sessions start in {}.", client.org),
        json!({ "key": if source == KeySource::Saved { "saved" } else { "environment" }, "org": client.org }),
    ))
}

/// The session file the tab's states go to, when Loomfox started this: as the session host
/// tells it, never `LOOMFOX_SESSION`, which could name another session.
fn session_file() -> Option<PathBuf> {
    crate::approval::session_file()
}

/// The task the session this runs in was started on, as the session host tells it; outside every
/// session (your own terminal), the one `LOOMFOX_TASK` names.
fn session_task() -> Option<String> {
    match crate::approval::agent_session() {
        Some(session) => session.task,
        None => std::env::var("LOOMFOX_TASK").ok().filter(|task| !task.is_empty()),
    }
}

fn record(status: SessionStatus, detail: &str) {
    if let Some(file) = session_file() {
        let _ = session::append(&file, SessionEvent::Status { status, detail: Some(detail.to_string()) });
    }
}

fn run(global: &Global, prompt: Vec<String>) -> Result<Out> {
    let result = follow(global, prompt);
    if let Err(fail) = &result {
        record(SessionStatus::Failed, &fail.message);
    }
    result
}

fn follow(global: &Global, prompt: Vec<String>) -> Result<Out> {
    let (api_key, _) = key::api_key()?.ok_or(NO_KEY)?;
    let mut task = prompt.join(" ");
    if task.trim().is_empty() && std::io::stdin().is_terminal() {
        print!("What should Devin do? ");
        let _ = std::io::stdout().flush();
        std::io::stdin().lock().read_line(&mut task).map_err(|error| error.to_string())?;
    }
    // A cloud session can't run `loomfox done`: this command reports for it when Devin finishes.
    let task = task.replace(loomfox_core::dispatch::FINISH, "");
    if task.trim().is_empty() {
        return Err("Say what Devin should do.".into());
    }
    let here = std::env::current_dir().ok();
    let repo = here.as_deref().and_then(loomfox_core::git::origin_url).and_then(|url| loomfox_core::pr::github_repo(&url));
    // Devin starts from GitHub, so only a branch that is there (a fresh task's isn't yet).
    let branch = here.as_deref().and_then(|dir| {
        let remote = |branch: &String| loomfox_core::git::has_ref(dir, &format!("refs/remotes/origin/{branch}"));
        loomfox_core::git::current_branch(dir).filter(remote)
    });
    let prompt = devin_cloud::prompt(&task, repo.as_deref(), branch.as_deref());
    let title: String = task.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim().chars().take(80).collect();

    // A task's Devin work is merged on GitHub, and only gh tells Loomfox about its pull request.
    if repo.is_some() && session_task().is_some() {
        loomfox_core::pr::ready()?;
    }

    let client = Arc::new(connect(&api_key)?);
    // From here Stop (the tab closing, Ctrl-C) puts Devin's session to sleep rather than leaving it running.
    loomfox_core::platform::catch_stop();
    let started = client.create(&prompt, Some(&title))?;
    // Noncanonical stdin so long pasted answers from the task page aren't truncated at MAX_CANON.
    let raw_stdin = Arc::new(Mutex::new(Some(loomfox_core::platform::RawStdin::enter())));
    struct RestoreRaw(Arc<Mutex<Option<loomfox_core::platform::RawStdin>>>);
    impl Drop for RestoreRaw {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.0.lock() {
                drop(guard.take());
            }
        }
    }
    // Restores stdin on every return from `follow`, even though the stop watcher holds an Arc.
    let _restore_stdin = RestoreRaw(raw_stdin.clone());
    // Held while a message is sent or a finished run is reported, so Stop doesn't archive under
    // a message (which would wake the session) or exit halfway through the report.
    let busy = Arc::new(Mutex::new(()));
    let finishing = Arc::new(AtomicBool::new(false));
    // Watched on its own thread, so a slow poll doesn't hold Stop past the host's kill.
    {
        let (client, started, busy, finishing, raw_stdin) =
            (client.clone(), started.clone(), busy.clone(), finishing.clone(), raw_stdin.clone());
        std::thread::spawn(move || loop {
            if loomfox_core::platform::stop_requested() {
                // Not past the host's kill, though.
                let until = Instant::now() + Duration::from_millis(1500);
                let held = loop {
                    match busy.try_lock() {
                        Ok(held) => break Some(held),
                        Err(_) if Instant::now() >= until => break None,
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                };
                stop(&client, &started, held, &busy, &finishing, &raw_stdin);
            }
            std::thread::sleep(Duration::from_millis(50));
        });
    }
    println!("Devin is on it: {}", started.url);
    match &repo {
        Some(repo) => println!("It works from {repo} on GitHub, so it sees what is pushed there."),
        None => println!("This folder isn't a GitHub repository, so Devin gets the task alone."),
    }
    println!("Type a line and press Return to send it to Devin.\n");
    record(SessionStatus::Working, &format!("Devin is starting: {}", started.url));

    let (lines, typed) = mpsc::channel::<String>();
    let echo_tty = std::io::stdin().is_terminal();
    std::thread::spawn(move || {
        let mut typed = devin_cloud::Typed::default();
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 4096];
        let mut echo = Vec::new();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) => {
                    if let Some(message) = typed.finish() {
                        let _ = lines.send(message);
                    }
                    return;
                },
                Ok(n) => {
                    echo.clear();
                    let ready = typed.push_with_echo(&buf[..n], echo_tty.then_some(&mut echo));
                    if echo_tty && !echo.is_empty() {
                        let mut stdout = std::io::stdout().lock();
                        let _ = stdout.write_all(&echo);
                        let _ = stdout.flush();
                    }
                    for message in ready {
                        if lines.send(message).is_err() {
                            return;
                        }
                    }
                },
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            }
        }
    });
    // What was sent from here, so it isn't printed back.
    let mut sent: HashSet<String> = HashSet::from([prompt.trim().to_string()]);
    let mut watch = Watch::default();
    let mut next = Instant::now();
    let mut unreachable = false;
    let mut input = true;
    loop {
        if Instant::now() >= next {
            next = Instant::now() + POLL;
            match client.get(&started.id).and_then(|remote| Ok((client.messages(&started.id)?, remote))) {
                Ok((messages, remote)) => {
                    unreachable = false;
                    for event in watch.update(&remote, &messages) {
                        let _held = busy.lock();
                        if loomfox_core::platform::stop_requested() {
                            break;
                        }
                        let is_finished = matches!(event, Event::Finished);
                        if is_finished {
                            finishing.store(true, Ordering::SeqCst);
                        }
                        show(global, &watch, &remote, &sent, event);
                        if is_finished {
                            finishing.store(false, Ordering::SeqCst);
                        }
                    }
                    if remote.is_over() {
                        let ended = format!("Devin's session ended: {}", remote.url);
                        return if remote.status == "error" { Err(ended.into()) } else { Ok(Out::new(ended, json!({ "session": remote.id, "url": remote.url }))) };
                    }
                },
                Err(error) if !unreachable => {
                    unreachable = true;
                    println!("{error} Trying again.");
                },
                Err(_) => {},
            }
        }
        if !input {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        match typed.recv_timeout(Duration::from_secs(1)) {
            Ok(line) if !line.trim().is_empty() => {
                let _held = busy.lock();
                if loomfox_core::platform::stop_requested() {
                    continue;
                }
                match client.send(&started.id, line.trim()) {
                    Ok(()) => {
                        sent.insert(line.trim().to_string());
                        println!("Sent.");
                        next = Instant::now() + Duration::from_secs(3);
                    },
                    Err(error) => println!("Not sent: {error}"),
                }
            },
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {},
            Err(mpsc::RecvTimeoutError::Disconnected) => input = false,
        }
    }
}

/// Stop: Devin's session goes to sleep (a message wakes it), and this program ends.
/// Never exits while `finish_run` is handing off a workflow step on the main thread.
fn stop(
    client: &Client<Curl>,
    remote: &devin_cloud::Remote,
    held: Option<std::sync::MutexGuard<'_, ()>>,
    busy: &Mutex<()>,
    finishing: &AtomicBool,
    raw_stdin: &Mutex<Option<loomfox_core::platform::RawStdin>>,
) -> ! {
    let said = match client.archive(&remote.id) {
        Ok(()) => format!("Stopped. Devin's session is asleep; a message wakes it: {}", remote.url),
        Err(error) => format!("Stopped, but Devin's session may still be running ({error}): {}", remote.url),
    };
    record(SessionStatus::Idle, &said);
    // The terminal may be gone.
    let _ = writeln!(std::io::stdout(), "{said}");
    // If `finish_run` was still holding `busy` when we timed out, wait for its hand-off to finish
    // before exiting the process.
    if held.is_none() && finishing.load(Ordering::SeqCst) {
        let _done = busy.lock();
    }
    if let Ok(mut guard) = raw_stdin.lock() {
        drop(guard.take());
    }
    loomfox_core::platform::stop_done();
    std::process::exit(0)
}

fn show(global: &Global, watch: &Watch, remote: &devin_cloud::Remote, sent: &HashSet<String>, event: Event) {
    match event {
        Event::Said(message) if message.from_devin => println!("Devin: {}\n", message.text.trim()),
        Event::Said(message) if !sent.contains(message.text.trim()) => println!("You (in the Devin app): {}\n", message.text.trim()),
        Event::Said(_) => {},
        Event::PullRequest(url) => {
            println!("Pull request: {url}");
            if let Some(task) = attach_pr(global, &url) {
                println!("It is {task}'s pull request now.");
            }
        },
        Event::State(status, detail) => {
            record(status, &detail);
            println!("· {detail}");
        },
        Event::Finished => {
            if let Some(said) = finish_run(global, watch, remote) {
                println!("{said}");
            }
        },
    }
}

/// The task's pull request, when the run is on a task in the same GitHub repository and the
/// task has none yet: the task, by key.
fn attach_pr(global: &Global, url: &str) -> Option<String> {
    let (repo, number) = devin_cloud::github_pr(url)?;
    let key = session_task()?;
    let project_id = std::env::var("LOOMFOX_PROJECT").ok()?;
    let here = crate::context::company(global).ok()?;
    let project = here.company.projects().into_iter().find(|project| project.id == project_id)?;
    let ours = loomfox_core::git::origin_url(&project.work_dir()).and_then(|url| loomfox_core::pr::github_repo(&url))?;
    if !ours.eq_ignore_ascii_case(&repo) {
        return None;
    }
    let foxes: Vec<String> = here.company.foxes().into_iter().map(|fox| fox.id).collect();
    let task = loomfox_core::task::get(&project, &foxes, &key).ok().filter(|task| task.pr.is_none())?;
    if let Err(error) = loomfox_core::task::set_pr_on_github(&project, &task, number) {
        eprintln!("loomfox: {key} doesn't name pull request #{number} yet: {error}");
        return None;
    }
    Some(key)
}

/// When Loomfox dispatched this on a task: the run is done, with Devin's last message and its
/// pull requests as the report, as `loomfox done --report` would.
fn finish_run(global: &Global, watch: &Watch, remote: &devin_cloud::Remote) -> Option<String> {
    std::env::var("LOOMFOX_DISPATCH").ok().filter(|n| !n.is_empty())?;
    let file = session_file()?.with_extension("devin-report.md");
    if let Err(error) = loomfox_core::write_atomic(&file, watch.report(remote).as_bytes()) {
        return Some(format!("Couldn't write Devin's report: {error}"));
    }
    Some(match crate::orchestrate::done(global, Some(file)) {
        Ok(out) => out.text,
        Err(fail) => fail.message,
    })
}
