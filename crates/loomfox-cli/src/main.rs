//! `loomfox`: Loomfox from the command line, for people and for agents.
//!
//! Data commands (companies, projects, foxes, tasks) read and write the Loomfox folder
//! (`LOOMFOX_ROOT`, else `~/loomfox`) directly; the app notices the changes. Agent commands talk
//! to the session host (`LOOMFOX_HOST_DIR`), starting it when needed, so a session launched
//! here shows up in the app as a tab in its task.
//!
//! Output is for people by default; `--json` prints one JSON document instead. Errors go to
//! stderr (and, with `--json`, as `{"error": …}` to stdout) with exit code 1; `agent wait`
//! exits 2 when it times out.

mod agent;
mod approval;
mod bridge;
mod browser;
mod cleanup;
mod cli;
mod context;
mod data;
mod design;
mod devin;
mod import;
mod orchestrate;
mod schema;
mod simulator;
mod skill;

use std::process::ExitCode;

use clap::Parser;
use serde_json::{Value, json};

use cli::{Cli, Command};

/// What a command prints: text for people and the same as JSON.
pub struct Out {
    pub text: String,
    pub json: Value,
}

impl Out {
    pub fn new(text: impl Into<String>, json: Value) -> Self {
        Self { text: text.into(), json }
    }
}

/// A command that failed: its message, and the exit code.
#[derive(Debug)]
pub struct Fail {
    pub message: String,
    pub code: u8,
}

impl From<String> for Fail {
    fn from(message: String) -> Self {
        Self { message, code: 1 }
    }
}

impl From<&str> for Fail {
    fn from(message: &str) -> Self {
        Self { message: message.into(), code: 1 }
    }
}

pub type Result<T> = std::result::Result<T, Fail>;

/// Has the session host keep a bot's post this command writes, as its session's own: the host
/// tells the session from the kernel, and keeps it only when it is by that session's bot.
fn keep_post(channel: &std::path::Path, post: &loomfox_core::channel::Post) -> bool {
    let (Some(dir), Ok(value)) = (loomfox_host::dir(), serde_json::to_value(post)) else { return false };
    // Yours from Terminal: outside every session, so no host is among this process's parents.
    if post.by == loomfox_core::fox::GOD {
        return loomfox_host::client::keep_terminal(&dir, &serde_json::json!({ "kind": "post", "channel": channel, "post": value })).is_ok();
    }
    loomfox_host::client::keep_post(&dir, channel, &value).is_ok()
}

/// [`keep_post`], for mail, task chat, activity and approval requests ([`loomfox_core::kept`]).
fn keep_item(kind: loomfox_core::kept::Kind, _scope: &std::path::Path, item: &serde_json::Value) -> bool {
    let Some(dir) = loomfox_host::dir() else { return false };
    // Yours from Terminal: a message, or an approval you filed (a hire), outside every session.
    let yours = match kind {
        loomfox_core::kept::Kind::Mail => item["mail"]["from"] == loomfox_core::fox::GOD && item["mail"]["origin"].is_string(),
        loomfox_core::kept::Kind::Request => item["requested_by"] == loomfox_core::approval::YOU_FROM_TERMINAL,
        _ => false,
    };
    if yours && loomfox_core::activity::you_at_terminal() {
        let mut body = item.clone();
        body["kind"] = kind.as_str().into();
        return loomfox_host::client::keep_terminal(&dir, &body).is_ok();
    }
    loomfox_host::client::keep_item(&dir, kind.as_str(), item).is_ok()
}

fn main() -> ExitCode {
    loomfox_core::channel::keep_through(keep_post);
    loomfox_core::kept::keep_through(keep_item);
    // Helpers other programs run, outside the documented commands: an agent's hook reporting
    // its state, and the session host itself.
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("hook") => {
            return match loomfox_agents::hook::run(&args[1..], std::io::stdin()) {
                Ok(output) => {
                    if let Some(print) = output.print {
                        println!("{print}");
                    }
                    if let (Some(session), Some(dir)) = (output.deliver_to, loomfox_host::dir()) {
                        loomfox_host::wake::deliver(&dir, &session, false);
                    }
                    ExitCode::SUCCESS
                },
                Err(error) => {
                    eprintln!("loomfox hook: {error}");
                    ExitCode::FAILURE
                },
            };
        },
        Some("shim" | "which-real" | "hook-settings") => {
            return match loomfox_host::shims::run(&args) {
                Some(Ok(print)) => {
                    println!("{print}");
                    ExitCode::SUCCESS
                },
                Some(Err(error)) => {
                    eprintln!("loomfox: {error}");
                    ExitCode::from(127)
                },
                None => ExitCode::FAILURE,
            };
        },
        Some("session-host") => {
            let Some(dir) = loomfox_host::dir() else {
                eprintln!("loomfox session-host: no HOME");
                return ExitCode::FAILURE;
            };
            // Never one host inside another's session: a bot could start one there, on a folder
            // of its own, to vouch for what it writes.
            let vouches = match loomfox_host::may_serve(&dir) {
                Ok(vouches) => vouches,
                Err(why) => {
                    eprintln!("loomfox session-host: {why}");
                    return ExitCode::FAILURE;
                },
            };
            // SIGTERM, SIGINT and SIGHUP stop it tidily: its sessions end, then it exits 0.
            loomfox_core::platform::catch_stop();
            // The same host as the app's (which starts it the same way): it keeps what sessions
            // write as their own bots, and the notes it writes are Loomfox's.
            if vouches {
                loomfox_core::channel::vouch_for_own_posts();
                // Debug builds (tests, whose bots come and go) leave that to the test.
                if !cfg!(debug_assertions) {
                    loomfox_core::kept::migrate_hired(&loomfox_core::kept::roots_served(loomfox_host::data_root()));
                }
            }
            return match loomfox_host::server::run_in(&dir, loomfox_host::data_root()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("loomfox session-host: {error}");
                    ExitCode::FAILURE
                },
            };
        },
        _ => {},
    }

    // Who runs this, and how agents are found and started from here, are what the session host
    // says of the session it runs in, never this process's own environment.
    approval::adopt_session_env();
    loomfox_core::activity::tell_actor(approval::mover);
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli) {
        Ok(out) => {
            if json {
                println!("{}", serde_json::to_string_pretty(&out.json).unwrap_or_default());
            } else if !out.text.is_empty() {
                println!("{}", out.text.trim_end());
            }
            ExitCode::SUCCESS
        },
        Err(fail) => {
            if json {
                println!("{}", json!({ "error": fail.message }));
            }
            eprintln!("loomfox: {}", fail.message);
            ExitCode::from(fail.code)
        },
    }
}

fn run(cli: Cli) -> Result<Out> {
    let global = context::Global { company: cli.company.clone(), json: cli.json };
    // A status move made as you here is a Terminal move: no one's until you say in the app that
    // it was you. The phone's bridge names its own moves.
    if !matches!(cli.command, Command::Bridge { .. }) {
        loomfox_core::activity::set_from_terminal();
        // Outside every session, what it posts and sends as you is yours "from Terminal", once
        // the session host has checked the same from the kernel.
        if approval::agent_session().is_none() {
            loomfox_core::activity::set_you_at_terminal();
        }
    }
    match cli.command {
        Command::Status => context::status(&global),
        Command::Open { dry_run } => context::open(dry_run),
        Command::AgentContext => Ok(schema::agent_context(&global)),
        Command::Company { command } => data::company(&global, command),
        Command::Project { command } => data::project(&global, command),
        Command::Worker { command } => data::fox(&global, command),
        Command::Task { command } => data::task(&global, command),
        Command::Design { command } => design::design(&global, command),
        Command::Approval { command } => approval::approval(&global, command),
        Command::Connector { command } => approval::connector(&global, command),
        Command::Usage { month } => approval::usage(&global, month),
        Command::Browser { command } => browser::browser(&global, command),
        Command::Simulator { command } => simulator::simulator(&global, command),
        Command::Agent { command } => agent::agent(&global, command),
        Command::Skills { command } => context::skills(command),
        Command::Devin { command } => devin::devin(&global, command),
        Command::Setup { command } => context::setup(command),
        Command::Bridge { once, every } => bridge::bridge(&global, once, every),
        Command::Cleanup { command } => cleanup::cleanup(command),
        Command::Import { from, dir, pick, no_sessions, dry_run } => import::import(&global, &from, dir, &pick, !no_sessions, dry_run),
        Command::Goal { command } => orchestrate::goal(&global, command),
        Command::Dispatch { command } => orchestrate::dispatches(&global, command),
        Command::Send { to, subject, body, body_file, task, interrupt } => {
            orchestrate::send(&global, to, subject, body, body_file, task, interrupt)
        },
        Command::Ask { subject, body, body_file } => orchestrate::ask(&global, subject, body, body_file),
        Command::Reply { id, body, body_file } => orchestrate::reply(&global, id, body, body_file),
        Command::Done { report } => orchestrate::done(&global, report),
        Command::Inbox => orchestrate::inbox(&global),
        Command::Channel { command } => orchestrate::channel(&global, command),
        Command::Dm { command } => orchestrate::dm(&global, command),
    }
}

#[cfg(test)]
mod testenv {
    #[test]
    fn tests_never_use_your_home_folder() {
        loomfox_testenv::assert_isolated();
    }
}
