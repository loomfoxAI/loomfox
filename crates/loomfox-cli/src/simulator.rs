//! `loomfox simulator …`: the iOS Simulator, driven by a bot (or by you). Every step goes to the
//! app over its simulator socket (`loomfox_host::simulator`); the app applies
//! `loomfox_core::simulator::gate` and runs it in the bot's Mobile tab, where the user sees it
//! and can take over.
//!
//! Exit codes: 0 done, 3 refused (or the user took over), 4 waiting for the user's approval.

use serde_json::{Value, json};

use crate::browser::who;
use crate::cli::{SimulatorCommand, SimulatorWho};
use crate::context::{self, Global, Here};
use crate::{Fail, Out, Result};

fn step(here: &Here, step: &str, args: Value, who_: SimulatorWho) -> Result<Out> {
    let fox = who(here, who_.worker)?;
    let env = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
    let request = json!({
        "company": here.company.path,
        "worker": fox,
        "task": who_.task.or_else(|| env("LOOMFOX_TASK")),
        "project": env("LOOMFOX_PROJECT"),
        // The bot's worktree: it builds and installs from here only.
        "dir": std::env::current_dir().ok(),
        "step": step,
        "device": who_.device,
        "why": who_.why,
        "args": args,
    });
    let dir = loomfox_host::dir().ok_or("No Loomfox app folder: set LOOMFOX_HOST_DIR or HOME.")?;
    let reply = loomfox_host::simulator::request(&dir, &request, loomfox_host::simulator::REPLY).map_err(|error| {
        Fail::from(match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                "The Loomfox app isn't open, so there is no simulator. Ask the user to open it (`loomfox open`).".to_string()
            },
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => "The Loomfox simulator didn't answer in time.".to_string(),
            _ => format!("Couldn't reach the Loomfox simulator: {error}"),
        })
    })?;
    let message = reply["message"].as_str().unwrap_or_default().to_string();
    match reply["status"].as_str() {
        Some("done") => Ok(Out::new(message, reply)),
        Some("waiting") => Err(Fail { message, code: 4 }),
        Some("refused") => Err(Fail { message, code: 3 }),
        _ => Err(if message.is_empty() { "The Loomfox simulator couldn't take that step.".into() } else { message.into() }),
    }
}

/// A path as the app should see it: absolute, from the command's folder.
fn absolute(path: std::path::PathBuf) -> std::path::PathBuf {
    if path.is_absolute() { path } else { std::env::current_dir().map(|dir| dir.join(&path)).unwrap_or(path) }
}

pub fn simulator(global: &Global, command: SimulatorCommand) -> Result<Out> {
    let here = context::company(global)?;
    match command {
        SimulatorCommand::List { who } => step(&here, "list", json!({}), who),
        SimulatorCommand::Boot { who } => step(&here, "boot", json!({}), who),
        SimulatorCommand::Screenshot { out, who } => {
            let out = absolute(out.unwrap_or_else(|| "screenshot.png".into()));
            step(&here, "screenshot", json!({ "out": out }), who)
        },
        SimulatorCommand::Tap { x, y, who } => step(&here, "tap", json!({ "x": x, "y": y }), who),
        SimulatorCommand::Swipe { x1, y1, x2, y2, secs, who } => {
            step(&here, "swipe", json!({ "x1": x1, "y1": y1, "x2": x2, "y2": y2, "secs": secs }), who)
        },
        SimulatorCommand::Type { text, who } => step(&here, "type", json!({ "text": text }), who),
        SimulatorCommand::Button { name, who } => {
            if loomfox_core::simulator::Button::parse(&name).is_none() {
                return Err(format!("No button {name}. Buttons: home, lock, side, siri.").into());
            }
            step(&here, "button", json!({ "name": name }), who)
        },
        SimulatorCommand::Openurl { url, who } => step(&here, "openurl", json!({ "url": url }), who),
        SimulatorCommand::Install { app, who } => step(&here, "install", json!({ "app": app.map(absolute) }), who),
        SimulatorCommand::Launch { bundle_id, who } => step(&here, "launch", json!({ "bundle_id": bundle_id }), who),
    }
}
