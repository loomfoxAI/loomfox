//! The end of a session, in one place. Three records say a session is over: its session file's
//! exit line, the session host's word that its program exited, and its dispatch's `ended` in
//! `runs/{n}.toml`. [`end_session`] writes the two on disk together (the exit line if missing,
//! then `ended` and how), hands the mail that waited for the run back to its worker, and lets
//! the workflow it was a step of see it. The host calls it when a program exits or is killed,
//! the app when a tab closes or the host is lost, `loomfox done` when a run reports, and
//! [`reconcile`] for whatever ended while nobody was looking (a crash, a reboot).

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::Company;
use crate::dispatch::{self, Owner, Run};
use crate::mail::{self, Mailbox};
use crate::platform::RealPath;

/// A run recorded this recently may not be in the host yet (the record is written before its
/// program is spawned): [`reconcile`] leaves it alone unless its session file says it ended.
pub const SPAWN_GRACE: u64 = 30;

/// How a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// `loomfox done`: the run reported. Its program may still run.
    Done,
    /// Its program exited by itself (`None`: a signal).
    Exited(Option<i32>),
    /// You ended it: closed its tab, discarded its task, stopped its workflow.
    Closed,
    /// The program went with the session host (a crash, a reboot) or with the app that ran it.
    HostLost,
    /// Its folder is gone (the project was removed or trashed).
    FolderGone,
    /// Its program never started.
    SpawnFailed,
}

impl How {
    /// What `ended_how` and the exit line's `how` say.
    pub fn word(self) -> &'static str {
        match self {
            How::Done => "done",
            How::Exited(_) => "exited",
            How::Closed => "closed",
            How::HostLost => "host_lost",
            How::FolderGone => "folder_gone",
            How::SpawnFailed => "spawn_failed",
        }
    }

    /// The exit line's `code`.
    pub fn code(self) -> Option<i32> {
        match self {
            How::Exited(code) => code,
            _ => None,
        }
    }

    /// Read back from an exit line.
    pub fn from_line(code: Option<i32>, how: Option<&str>) -> How {
        match how {
            Some("closed") => How::Closed,
            Some("host_lost") => How::HostLost,
            Some("folder_gone") => How::FolderGone,
            Some("spawn_failed") => How::SpawnFailed,
            _ => How::Exited(code),
        }
    }
}

/// A session file's exit line, if it has one: its code and how. One before a `resumed` or
/// `restarted` line (its program started again in its place, [`reopen`]) doesn't count.
pub fn exit_line(session_file: &Path) -> Option<(Option<i32>, Option<String>)> {
    let text = crate::read_regular(session_file)?;
    for line in text.lines().rev() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        match value.get("event").and_then(serde_json::Value::as_str) {
            Some("resumed" | "restarted") => return None,
            Some("exit") => {
                let code = value.get("code").and_then(serde_json::Value::as_i64).and_then(|code| i32::try_from(code).ok());
                return Some((code, value.get("how").and_then(serde_json::Value::as_str).map(str::to_string)));
            },
            _ => {},
        }
    }
    None
}

/// The run of the session in `session_file` goes on: its program went with the host and starts
/// again in its place (the caller writes the `resumed` line). A run that ended with the host
/// isn't over; one that ended any other way stays ended. The run, if it is one.
///
/// Ending it with the host handed its waiting mail back to its worker ([`hand_back`]); the run
/// takes that mail again here, as [`dispatch::start`] hands a new run its worker's held mail, so
/// the recovered session is handed what was waiting for it the usual way (its tab's retry, its
/// Stop hook). The mail moves before the run is marked live: stopped in between, the run is still
/// one ended with the host, recovered again next time, and the mail is in its box either way.
pub fn reopen(session_file: &Path) -> Option<Run> {
    let (company, mut run) = dispatch::by_session_file(session_file)?;
    let lost = run.ended.is_some() && run.ended_how.as_deref() == Some(How::HostLost.word());
    if let Some(worker) = run.worker.as_ref().filter(|_| lost || run.ended.is_none())
        && let Err(error) = mail::hand_over(&company, &Mailbox::Worker(worker.clone()), &Mailbox::Dispatch(run.n))
    {
        eprintln!("loomfox: could not hand dispatch {} its mail again: {error}", run.n);
    }
    if lost {
        run.ended = None;
        run.ended_how = None;
        run.owner = None;
        if let Err(error) = dispatch::save(&run) {
            eprintln!("loomfox: could not reopen dispatch {}: {error}", run.n);
        }
    }
    Some(run)
}

/// Appends the exit line to a session file that has none. A file that doesn't exist isn't made.
/// True when it wrote one. The one exception: [`How::Closed`] on a session whose exit line says
/// otherwise (you closed the tab of a program that had ended, or dismissed a session read as
/// crashed) appends a second exit line, with the first one's code, saying `closed`; the last
/// exit line is the one read.
pub fn write_exit_line(session_file: &Path, how: How) -> std::io::Result<bool> {
    if !session_file.is_file() {
        return Ok(false);
    }
    let code = match exit_line(session_file) {
        None => how.code(),
        Some((code, said)) if how == How::Closed && said.as_deref() != Some(How::Closed.word()) => code,
        Some(_) => return Ok(false),
    };
    let mut line = serde_json::json!({ "ts": crate::time::now(), "event": "exit", "code": code, "how": how.word() }).to_string();
    line.push('\n');
    // One write on a file opened for appending: hooks' lines and this one don't interleave.
    let mut file = std::fs::OpenOptions::new().append(true).open(session_file)?;
    file.write_all(line.as_bytes())?;
    Ok(true)
}

/// Ends the session in `session_file`: its exit line (unless it only reported, [`How::Done`]),
/// then its dispatch, if it is one and hasn't ended. Safe to call more than once and from more
/// than one process: what is already recorded stays. The run it ended, if it ended one.
pub fn end_session(session_file: &Path, how: How) -> Option<Run> {
    exit(session_file, how);
    let (company, run) = dispatch::by_session_file(session_file)?;
    end_run(&company, run, how)
}

/// [`end_session`] for a run in hand (one whose program never started, say).
pub fn end(company: &Path, run: Run, how: How) -> Option<Run> {
    exit(&run.session_file, how);
    end_run(company, run, how)
}

/// The exit line, unless the run only reported.
fn exit(session_file: &Path, how: How) {
    if how == How::Done {
        return;
    }
    if let Err(error) = write_exit_line(session_file, how) {
        eprintln!("loomfox: could not write {}: {error}", session_file.display());
    }
    // Its program is gone: the connectors' config written for its launch goes too. Recovered,
    // it is handed a new one.
    dispatch::forget_launch_config(session_file);
}

/// Marks `run` ended (`how`) unless it already is, as read from disk again: the host and the
/// app may both get here, and a run that reported keeps its `done`. Its waiting mail goes back
/// to its worker, and a workflow it was a step of fails or stops at once.
pub fn end_run(company: &Path, run: Run, how: How) -> Option<Run> {
    let mut run = dispatch::read(&run.file).unwrap_or(run);
    if run.ended.is_some() {
        return None;
    }
    run.ended = Some(crate::time::now());
    run.ended_how = Some(how.word().to_string());
    if let Err(error) = dispatch::save(&run) {
        eprintln!("loomfox: could not end dispatch {}: {error}", run.n);
        return None;
    }
    hand_back(company, &run);
    if let Some(company) = Company::open(company) {
        crate::workflow_run::reconcile(&company);
    }
    Some(run)
}

/// The mail that waited for an ended run: to another of its worker's runs still going, else to
/// the worker's own box, which its next run is handed ([`dispatch::start`]).
pub fn hand_back(company: &Path, run: &Run) {
    let Some(worker) = &run.worker else { return };
    let from = Mailbox::Dispatch(run.n);
    if mail::waiting(company, &from).is_empty() {
        return;
    }
    let other = Company::open(company).and_then(|company| {
        dispatch::list(&company).into_iter().rev().find(|other| other.n != run.n && other.worker.as_deref() == Some(worker.as_str()) && other.ended.is_none())
    });
    let to = match other {
        Some(other) => Mailbox::Dispatch(other.n),
        None => Mailbox::Worker(worker.clone()),
    };
    if let Err(error) = mail::hand_over(company, &from, &to) {
        eprintln!("loomfox: could not hand dispatch {}'s mail back: {error}", run.n);
    }
}

/// Mail was just put in the box of dispatch `n`. If its session ended meanwhile, its mail was
/// handed back before this one came: this goes the same way now, so none waits for a program
/// that is gone. (A run that only reported, [`How::Done`], still runs, and gets its mail.)
pub fn posted(company: &Company, n: u32) {
    if let Some(run) = dispatch::get(company, n).filter(|run| exit_line(&run.session_file).is_some()) {
        hand_back(&company.path, &run);
    }
}

/// The session files whose programs run: the session host's live sessions and the app's own
/// terminals. Paths are kept and compared canonically, so a root reached through a symlink
/// (`/var` and `/private/var`) is one root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveSet {
    files: HashSet<PathBuf>,
    /// Whose word the list is: the host (its folder, canonical) and the app (its pid) whose
    /// programs it lists in full. A run another one owns isn't judged by this list.
    host: Option<PathBuf>,
    app: Option<u32>,
}

impl LiveSet {
    pub fn new(files: impl IntoIterator<Item = PathBuf>) -> Self {
        Self { files: files.into_iter().map(|file| canonical(&file)).collect(), host: None, app: None }
    }

    /// The list is everything the host in `dir` runs.
    pub fn of_host(mut self, dir: &Path) -> Self {
        self.host = Some(canonical(dir));
        self
    }

    /// The list includes everything this app (pid `pid`) runs in its own terminals.
    pub fn of_app(mut self, pid: u32) -> Self {
        self.app = Some(pid);
        self
    }

    /// Whether this list speaks for a run its `owner` runs: the same host folder, or the same
    /// app. A run no one claimed yet (or from before owners) is judged by any list.
    fn speaks_for(&self, owner: Option<&Owner>) -> bool {
        match owner {
            None => true,
            Some(owner) if owner.by == "app" => self.app == Some(owner.pid),
            Some(owner) => owner.dir.as_deref().is_some_and(|dir| self.host.as_deref() == Some(dir)),
        }
    }

    /// A program started for `file` since the list was made.
    pub fn insert(&mut self, file: &Path) {
        self.files.insert(canonical(file));
    }

    pub fn contains(&self, file: &Path) -> bool {
        self.files.contains(file) || self.files.contains(&canonical(file))
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// The files, canonical.
    pub fn files(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.files.iter().cloned()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

fn canonical(path: &Path) -> PathBuf {
    path.real_path().unwrap_or_else(|_| path.to_path_buf())
}

/// Records what runs the program of the dispatch whose session is `session_file`: a host, or an
/// app in its own terminal, just before it starts the program (so the program's own end, which
/// rewrites the record, can't race it). Not a dispatch, or already ended:
/// nothing.
pub fn claim(session_file: &Path, owner: Owner) {
    let Some((_, mut run)) = dispatch::by_session_file(session_file) else { return };
    let owner = Owner { dir: owner.dir.map(|dir| canonical(&dir)), ..owner };
    if run.ended.is_some() || run.owner.as_ref() == Some(&owner) {
        return;
    }
    run.owner = Some(owner);
    if let Err(error) = dispatch::save(&run) {
        eprintln!("loomfox: could not record who runs dispatch {}: {error}", run.n);
    }
}

/// The owner a host in `dir` (this process) records.
pub fn host_owner(dir: &Path) -> Owner {
    Owner { by: "host".into(), pid: std::process::id(), dir: Some(dir.to_path_buf()) }
}

/// The owner an app (this process) records for a program in its own terminal.
pub fn app_owner() -> Owner {
    Owner { by: "app".into(), pid: std::process::id(), dir: None }
}

/// Ends every run of `company` that is over though its record says otherwise: its session file
/// has an exit line, its session file is gone, or its program isn't running. That last only on
/// the word of what runs it: `live`, the list of the host (or app) that owns it, or, for one
/// owned by another host or app, that one's pid being gone. A run younger than
/// [`SPAWN_GRACE`] with no exit line is left to start. Then the workflows look again. Returns
/// the runs it ended.
pub fn reconcile(company: &Company, live: Option<&LiveSet>) -> Vec<Run> {
    let now = crate::time::now_secs();
    let mut ended = Vec::new();
    for run in dispatch::list(company).into_iter().filter(|run| run.ended.is_none()) {
        let settled = crate::time::parse_rfc3339(&run.started).is_none_or(|started| started + SPAWN_GRACE <= now);
        let how = match exit_line(&run.session_file) {
            Some((code, how)) => How::from_line(code, how.as_deref()),
            None if !settled => continue,
            None if !run.session_file.exists() => How::FolderGone,
            None => match live {
                Some(live) if live.speaks_for(run.owner.as_ref()) => {
                    if live.contains(&run.session_file) {
                        continue;
                    }
                    How::HostLost
                },
                // Another's run: over only once that one is gone.
                _ => match &run.owner {
                    Some(owner) if !crate::platform::process_alive(owner.pid) => How::HostLost,
                    _ => continue,
                },
            },
        };
        if let Some(run) = end(&company.path, run, how) {
            ended.push(run);
        }
    }
    crate::workflow_run::reconcile(company);
    ended
}

/// [`reconcile`] for every company under `root`.
pub fn reconcile_root(root: &Path, live: Option<&LiveSet>) -> Vec<Run> {
    let Ok(loomfox) = crate::Loomfox::open(root) else { return Vec::new() };
    loomfox.globes().iter().flat_map(|globe| globe.companies()).flat_map(|company| reconcile(&company, live)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fox::{GOD, NewFox, create_fox};
    use crate::mail::{Kind, NewMail, post};

    /// A restart after the host went (no conversation id was known) reopens the session as a
    /// resume does: the exit before it no longer counts, nor what it said before.
    #[test]
    fn a_restart_like_a_resume_leaves_the_exit_before_behind() {
        let dir = tempfile::tempdir().unwrap();
        for word in ["resumed", "restarted"] {
            let file = dir.path().join(format!("{word}.jsonl"));
            let lines = [
                r#"{"ts":"2026-12-12T15:39:02Z","event":"start","session":"s","agent":"claude","worktree":"/x"}"#.to_string(),
                r#"{"ts":"2026-12-12T16:00:00Z","event":"status","status":"working"}"#.to_string(),
                r#"{"ts":"2026-12-12T17:26:42Z","event":"exit","code":null,"how":"host_lost"}"#.to_string(),
                format!(r#"{{"ts":"2026-12-12T17:26:43Z","event":"{word}","cmd":"claude"}}"#),
            ];
            std::fs::write(&file, lines.join("\n") + "\n").unwrap();
            assert_eq!(exit_line(&file), None, "{word}");
            let session = crate::usage::read_session(&file, "").unwrap();
            assert!(!session.exited && session.status.is_none(), "{word}: {session:?}");
        }
    }

    /// `globes/me/companies/co`, with a folder project `shop` and two workers.
    fn company() -> (tempfile::TempDir, Company) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("globes/me/companies/co");
        std::fs::create_dir_all(path.join("projects/shop/sessions")).unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        std::fs::write(path.join("projects/shop/project.toml"), "name = \"Shop\"\nkind = \"folder\"\n").unwrap();
        for (id, to) in [("reed", GOD), ("ren", "reed")] {
            create_fox(&path, &NewFox { id: id.into(), name: id.to_uppercase(), reports_to: to.into(), ..NewFox::default() }).unwrap();
        }
        let company = Company::open(&path).unwrap();
        (dir, company)
    }

    /// A dispatch to `worker`, its session file started (as a launch writes it), recorded
    /// `age` seconds ago.
    fn launched(company: &Company, worker: &str, age: u64) -> Run {
        let project = company.projects().into_iter().find(|project| project.id == "shop").unwrap();
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let file = project.sessions_dir().join(format!("2026-12-12-000000-s{n}.jsonl"));
        std::fs::write(&file, format!("{{\"ts\":\"{}\",\"event\":\"start\",\"agent\":\"claude\",\"fox\":\"{worker}\"}}\n", crate::time::now())).unwrap();
        let mut run = crate::dispatch::start(&company.path, crate::dispatch::NewRun {
            project: &project,
            task: None,
            worker: Some(worker.into()),
            by: None,
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: format!("s{n}"),
            session_file: file,
        })
        .unwrap();
        run.started = crate::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(crate::time::now_secs() - age));
        crate::dispatch::save(&run).unwrap();
        run
    }

    fn mail_to(company: &Company, n: u32) {
        let mail = NewMail {
            from: GOD.into(),
            from_name: "You".into(),
            to: format!("dispatch:{n}"),
            kind: Kind::Message,
            subject: String::new(),
            body: "one more thing".into(),
            reply_to: None,
            task: None,
            interrupt: false,
            about: None,
        };
        post(&company.path, &Mailbox::Dispatch(n), mail).unwrap();
    }

    fn exit_lines(file: &Path) -> usize {
        crate::read_regular(file).unwrap().lines().filter(|line| line.contains("\"event\":\"exit\"")).count()
    }

    #[test]
    fn an_agent_that_exits_without_done_ends_its_run_and_its_mail_goes_back() {
        let (_dir, company) = company();
        let run = launched(&company, "ren", 0);
        mail_to(&company, run.n);
        let ended = end_session(&run.session_file, How::Exited(Some(0))).expect("its run ends");
        assert_eq!(ended.ended_how.as_deref(), Some("exited"));
        let read = crate::dispatch::get(&company, run.n).unwrap();
        assert!(read.ended.is_some());
        assert_eq!(exit_line(&run.session_file), Some((Some(0), Some("exited".into()))));
        // The mail that waited for the run waits for the worker's next one now.
        assert!(mail::waiting(&company.path, &Mailbox::Dispatch(run.n)).is_empty());
        assert_eq!(mail::waiting(&company.path, &Mailbox::Worker("ren".into())).len(), 1);
        // Once only: a second end (the app, after the host) changes nothing.
        assert!(end_session(&run.session_file, How::HostLost).is_none());
        assert_eq!(exit_lines(&run.session_file), 1);
        assert_eq!(crate::dispatch::get(&company, run.n).unwrap().ended_how.as_deref(), Some("exited"));
        // The worker's next run is handed it.
        let next = launched(&company, "ren", 0);
        assert_eq!(mail::waiting(&company.path, &Mailbox::Dispatch(next.n)).len(), 1);
    }

    /// Mail sent to a run after it ended (a message, or your answer to a question it asked
    /// before it crashed) goes where its waiting mail went: never into a box nobody reads.
    #[test]
    fn mail_to_a_run_that_ended_reaches_its_worker() {
        use crate::orchestrate::{self, Message, Sender, Sent};
        let (_dir, company) = company();
        let run = launched(&company, "ren", 0);
        let asked = post(&company.path, &Mailbox::God, NewMail {
            from: run.handle(),
            from_name: "REN".into(),
            to: GOD.into(),
            kind: Kind::Question,
            subject: "Colours".into(),
            body: "Orange or cream?".into(),
            reply_to: None,
            task: None,
            interrupt: false,
            about: None,
        })
        .unwrap();
        end_session(&run.session_file, How::HostLost).unwrap();
        let to = run.handle();
        let message = Message { to: &to, kind: Kind::Message, subject: String::new(), body: "Still there?".into(), reply_to: None, task: None, interrupt: false, about: None };
        let sent = orchestrate::send(&company, &Sender::You, message, &[]).unwrap();
        assert!(matches!(&sent, Sent::Posted(boxes) if boxes.iter().all(|(mailbox, _)| *mailbox == Mailbox::Worker("ren".into()))), "{sent:?}");
        orchestrate::reply(&company, &Sender::You, &asked.id, "Cream.".into(), &[]).unwrap();
        assert!(mail::waiting(&company.path, &Mailbox::Dispatch(run.n)).is_empty());
        assert_eq!(mail::waiting(&company.path, &Mailbox::Worker("ren".into())).len(), 2);
        // Its next run is handed both.
        let next = launched(&company, "ren", 0);
        assert_eq!(mail::waiting(&company.path, &Mailbox::Dispatch(next.n)).len(), 2);
    }

    #[test]
    fn mail_of_an_ended_run_goes_to_its_workers_live_run() {
        let (_dir, company) = company();
        let first = launched(&company, "ren", 0);
        let second = launched(&company, "ren", 0);
        mail_to(&company, first.n);
        end_session(&first.session_file, How::Closed).unwrap();
        assert_eq!(mail::waiting(&company.path, &Mailbox::Dispatch(second.n)).len(), 1);
        assert_eq!(exit_line(&first.session_file), Some((None, Some("closed".into()))));
    }

    /// Dismiss in Needs you: a session that went down without saying how (a bare hang-up, as
    /// before end reasons) is closed by you through the one end, its dispatch ends as closed and
    /// the mail that waited for it goes back to its worker. Once only.
    #[test]
    fn a_dismissed_run_ends_closed_and_its_mail_goes_back() {
        let (_dir, company) = company();
        let run = launched(&company, "ren", 0);
        mail_to(&company, run.n);
        let hangup = format!("{{\"ts\":\"{}\",\"event\":\"exit\",\"code\":null}}\n", crate::time::now());
        std::fs::OpenOptions::new().append(true).open(&run.session_file).unwrap().write_all(hangup.as_bytes()).unwrap();
        assert!(!crate::usage::closed_by_you(&run.session_file), "a bare hang-up reads as a crash");

        let ended = end_session(&run.session_file, How::Closed).expect("its run ends");
        assert_eq!(ended.ended_how.as_deref(), Some("closed"));
        assert_eq!(crate::dispatch::get(&company, run.n).unwrap().ended_how.as_deref(), Some("closed"));
        assert_eq!(exit_line(&run.session_file), Some((None, Some("closed".into()))));
        assert!(crate::usage::closed_by_you(&run.session_file));
        assert!(mail::waiting(&company.path, &Mailbox::Dispatch(run.n)).is_empty());
        assert_eq!(mail::waiting(&company.path, &Mailbox::Worker("ren".into())).len(), 1);
        // No `closed` event line: the exit line is the one mark.
        assert!(!crate::read_regular(&run.session_file).unwrap().contains("\"event\":\"closed\""));
        // Again (the host reaping it, a second click): nothing more.
        assert!(end_session(&run.session_file, How::Closed).is_none());
        assert_eq!(exit_lines(&run.session_file), 2);
        // Any other end after a clean exit still writes nothing.
        let other = launched(&company, "ren", 0);
        end_session(&other.session_file, How::Exited(Some(0))).unwrap();
        assert!(end_session(&other.session_file, How::HostLost).is_none());
        assert_eq!(exit_lines(&other.session_file), 1);
    }

    #[test]
    fn a_run_that_reported_keeps_done() {
        let (_dir, company) = company();
        let mut run = launched(&company, "ren", 0);
        run.ended = Some(crate::time::now());
        run.ended_how = Some("done".into());
        crate::dispatch::save(&run).unwrap();
        // Its program exits later: the exit line is written, the run stays done.
        assert!(end_session(&run.session_file, How::Exited(Some(0))).is_none());
        assert_eq!(exit_lines(&run.session_file), 1);
        assert_eq!(crate::dispatch::get(&company, run.n).unwrap().ended_how.as_deref(), Some("done"));
    }

    /// After a reboot (or a host crash) the new host runs nothing: every run that was going is
    /// ended "host lost" when it starts, and so is any whose session file already says it
    /// exited. One just recorded, still being launched, is left to start.
    /// A pid that ran and is gone.
    fn gone_pid() -> u32 {
        let mut child = std::process::Command::new(if cfg!(windows) { "cmd" } else { "true" })
            .args(if cfg!(windows) { &["/C", "exit"][..] } else { &[][..] })
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    /// A host that starts while an app runs agents in its own terminals (it couldn't reach a
    /// host) leaves those runs to the app: they end once that app is gone, not on the sweep.
    #[test]
    fn a_starting_host_leaves_the_runs_an_app_runs_itself() {
        let (dir, company) = company();
        let host_dir = dir.path().join("host");
        let mine = launched(&company, "ren", 3600);
        claim(&mine.session_file, app_owner());
        assert_eq!(crate::dispatch::get(&company, mine.n).unwrap().owner.map(|owner| owner.by), Some("app".into()));
        assert!(reconcile_root(dir.path(), Some(&LiveSet::default().of_host(&host_dir))).is_empty(), "the app still runs it");
        // The app's own list does speak for it.
        assert!(reconcile(&company, Some(&LiveSet::new([mine.session_file.clone()]).of_app(std::process::id()))).is_empty());
        // The app that ran it is gone: then it is over, with or without a host's word.
        let left = launched(&company, "reed", 3600);
        claim(&left.session_file, Owner { by: "app".into(), pid: gone_pid(), dir: None });
        let ended = reconcile(&company, None);
        assert_eq!(ended.iter().map(|run| run.n).collect::<Vec<_>>(), [left.n]);
        assert_eq!(ended[0].ended_how.as_deref(), Some("host_lost"));
        assert!(crate::dispatch::get(&company, mine.n).unwrap().ended.is_none());
    }

    /// Two hosts (two `LOOMFOX_HOST_DIR`s) on one Loomfox folder: each settles only its own
    /// runs. The other's end once its host's pid is gone.
    #[test]
    fn a_second_host_leaves_the_first_hosts_runs() {
        let (dir, company) = company();
        let (first, second) = (dir.path().join("first"), dir.path().join("second"));
        std::fs::create_dir_all(&first).unwrap();
        let run = launched(&company, "ren", 3600);
        claim(&run.session_file, host_owner(&first));
        let ended = reconcile_root(dir.path(), Some(&LiveSet::default().of_host(&second)));
        assert!(ended.is_empty(), "the first host's run is not the second's to end");
        assert!(reconcile(&company, None).is_empty(), "its host still runs (it is this process)");
        // Its own host's word ends it; the folder is compared canonically.
        let through = dir.path().join("first-link");
        crate::platform::symlink(&first, &through).unwrap();
        let ended = reconcile(&company, Some(&LiveSet::default().of_host(&through)));
        assert_eq!(ended.iter().map(|run| run.n).collect::<Vec<_>>(), [run.n]);
        // One whose host died and that no host answers for: over once that pid is gone.
        let orphan = launched(&company, "reed", 3600);
        claim(&orphan.session_file, Owner { by: "host".into(), pid: gone_pid(), dir: Some(first.clone()) });
        let ended = reconcile_root(dir.path(), Some(&LiveSet::default().of_host(&second)));
        assert_eq!(ended.iter().map(|run| run.n).collect::<Vec<_>>(), [orphan.n]);
    }

    #[test]
    fn after_a_reboot_every_stale_run_is_ended_on_start() {
        let (dir, company) = company();
        let stale: Vec<Run> = (0..3).map(|_| launched(&company, "ren", 3600)).collect();
        let exited = launched(&company, "reed", 3600);
        crate::run_end::write_exit_line(&exited.session_file, How::Exited(Some(2))).unwrap();
        let launching = launched(&company, "reed", 1);
        let ended = reconcile_root(dir.path(), Some(&LiveSet::default()));
        assert_eq!(ended.len(), 4);
        for run in &stale {
            let read = crate::dispatch::get(&company, run.n).unwrap();
            assert_eq!(read.ended_how.as_deref(), Some("host_lost"), "dispatch {}", run.n);
            assert_eq!(exit_line(&run.session_file), Some((None, Some("host_lost".into()))));
        }
        assert_eq!(crate::dispatch::get(&company, exited.n).unwrap().ended_how.as_deref(), Some("exited"));
        assert!(crate::dispatch::get(&company, launching.n).unwrap().ended.is_none());
        // Nothing is left to read as working.
        for run in &stale {
            let session = crate::usage::read_session(&run.session_file, "shop").unwrap();
            assert!(session.exited);
            let facts = crate::task_state::SessionFacts { session: &session, liveness: crate::task_state::Liveness::Unknown, open_jobs: Vec::new(), turn_runs: None };
            let state = crate::task_state::derive(crate::task::TaskStatus::Doing, &[facts], 0, crate::time::now_secs());
            assert!(!state.face(crate::time::now_secs()).running, "{state:?}");
        }
        // Without the host's word, only exit lines count.
        let quiet = launched(&company, "ren", 3600);
        assert!(reconcile(&company, None).is_empty());
        assert!(crate::dispatch::get(&company, quiet.n).unwrap().ended.is_none());
    }

    /// A Loomfox root reached through a symlink: the host lists the real path, the run was
    /// recorded through the link (or the other way round). It is one file, and still live.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_root_is_one_root() {
        let (dir, company) = company();
        let link = dir.path().parent().unwrap().join(format!("lf-link-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(dir.path(), &link).unwrap();
        let run = launched(&company, "ren", 3600);
        let real = run.session_file.real_path().unwrap();
        let linked = link.join(real.strip_prefix(dir.path().real_path().unwrap()).unwrap());
        assert_ne!(linked, real);
        for (listed, asked) in [(&real, &linked), (&linked, &real)] {
            let live = LiveSet::new([listed.clone()]);
            assert!(live.contains(asked), "{} listed, {} asked", listed.display(), asked.display());
        }
        // The run, recorded through the link, is live by the host's real path: not ended.
        let through = Company::open(&link.join("globes/me/companies/co")).unwrap();
        assert!(reconcile(&through, Some(&LiveSet::new([real.clone()]))).is_empty());
        assert!(crate::dispatch::get(&company, run.n).unwrap().ended.is_none());
        assert!(crate::orchestrate::is_live(&run, &[real]));
        std::fs::remove_file(&link).unwrap();
    }

    #[test]
    fn a_session_whose_file_is_gone_is_ended() {
        let (dir, company) = company();
        let run = launched(&company, "ren", 3600);
        std::fs::remove_file(&run.session_file).unwrap();
        reconcile_root(dir.path(), None);
        assert_eq!(crate::dispatch::get(&company, run.n).unwrap().ended_how.as_deref(), Some("folder_gone"));
    }

    /// A workflow's step whose worker exited without `loomfox done`: the run fails at that
    /// step at once (no minute's wait), and closing it stops the run instead.
    #[test]
    fn a_workflow_step_whose_worker_exited_fails_the_run() {
        use crate::workflow::{Step, Who, Workflow, WorksIn};
        use crate::workflow_run::Status;
        let (_dir, company) = company();
        let one = |id: &str| Workflow {
            id: id.into(),
            name: "Check".into(),
            budget_per_run: 10.0,
            created: "2026-11-30T08:00:00Z".into(),
            works_in: WorksIn { project: Some("shop".into()), channel: None },
            steps: vec![Step { title: "Look".into(), rule: "Look.".into(), who: Who::Worker { id: "ren".into() } }],
            ..Workflow::default()
        };
        for (id, how, status) in [("exits", How::Exited(Some(0)), Status::Failed), ("closed", How::Closed, Status::Stopped)] {
            let workflow = crate::workflow::create(&company, &one(id)).unwrap();
            let (mut flow, _) = crate::workflow_run::start_now(&company, &workflow).unwrap();
            let run = launched(&company, "ren", 0);
            crate::workflow_run::record_dispatch(&mut flow, run.n).unwrap();
            end_session(&run.session_file, how).unwrap();
            let read = crate::workflow_run::get(&company.path, &workflow.id, &flow.id).unwrap();
            assert_eq!(read.status, status, "{id}: {}", read.reason);
            assert!(read.ended.is_some());
        }
    }
}
