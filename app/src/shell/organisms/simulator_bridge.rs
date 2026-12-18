//! The app's side of `loomfox simulator`: steps arrive on `simulator.sock`
//! (`loomfox_host::simulator`) and run here, one at a time, in a Mobile tab that belongs to the
//! bot (`Driver`), where the user sees every touch and can take over. Each step is checked with
//! `loomfox_core::simulator::gate` first: a bot's first step in a task waits for the user's
//! answer, and erasing, location, privacy, sign-in and installing an app from outside the bot's
//! worktree ask every time. While the user has taken over, a bot's step is refused.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, AsyncApp, Entity, WindowHandle};
use loomfox_core::approval::{self, Kind, Scope, Status};
use loomfox_core::simulator::{self as sim, Backend, Button, Device, Gate, Input};
use serde_json::{Value, json};

use crate::shell::Shell;
use crate::shell::organisms::browser::Driver;
use crate::shell::organisms::browser_bridge::you_row;
use crate::shell::organisms::simulator::{Asking, Place, SimAnswer, SimulatorView};
use crate::tabs::{OpenTab, Tab};

/// How long a step waits for the tab to find the simulator, and for a device to start.
const FIND: Duration = Duration::from_secs(30);
const BOOT: Duration = Duration::from_secs(180);
/// Log lines a step's answer carries: the bot reads the app's log too.
const LOG_LINES: usize = 20;

/// Work on the simulator, off the main thread.
type Work = Box<dyn FnOnce(Arc<dyn Backend>) -> Result<Value, String> + Send>;

struct Job {
    request: Value,
    reply: std::sync::mpsc::Sender<Value>,
}

fn reply(status: &str, message: impl Into<String>) -> Value {
    json!({ "status": status, "message": message.into() })
}

/// Listens on `simulator.sock` for this app, and runs the steps that arrive on `window`.
pub fn start(window: WindowHandle<Shell>, cx: &mut App) {
    let Some(dir) = loomfox_host::dir() else { return };
    let (send, jobs) = async_channel::unbounded::<Job>();
    let served = loomfox_host::simulator::serve(&dir, move |request| {
        let (reply_to, answer) = std::sync::mpsc::channel();
        if send.send_blocking(Job { request, reply: reply_to }).is_err() {
            return reply("failed", "The Loomfox app is closing.");
        }
        answer
            .recv_timeout(loomfox_host::simulator::REPLY)
            .unwrap_or_else(|_| reply("failed", "The Loomfox simulator didn't answer in time."))
    });
    if let Err(error) = served {
        eprintln!("loomfox: simulator socket: {error}");
        return;
    }
    cx.spawn(async move |cx| {
        while let Ok(job) = jobs.recv().await {
            let answer = run(&job.request, window, cx).await;
            let _ = job.reply.send(answer);
        }
    })
    .detach();
}

/// The device a step names (by name or udid), else the one the tab shows, else the first
/// started, else the first listed.
fn pick(devices: &[Device], named: Option<&str>, shown: Option<&Device>) -> Result<Device, String> {
    if let Some(named) = named.map(str::trim).filter(|named| !named.is_empty()) {
        let lower = named.to_lowercase();
        return devices
            .iter()
            .find(|device| device.udid == named || device.name.to_lowercase() == lower)
            .or_else(|| devices.iter().find(|device| device.name.to_lowercase().contains(&lower)))
            .cloned()
            .ok_or_else(|| format!("No simulator called {named}. `loomfox simulator list` shows them."));
    }
    shown
        .cloned()
        .or_else(|| devices.iter().find(|device| device.booted).cloned())
        .or_else(|| devices.first().cloned())
        .ok_or_else(|| "There are no iOS simulators. Install one in Xcode › Settings › Components.".into())
}

/// What a step asks the gate about: `use`; `install-other` for an app from outside the bot's
/// worktree; `launch-other` for any app but the one built from it, like Settings (with what it is).
fn action(step: &str, args: &Value, worktree: Option<&Path>, own: Option<&str>) -> (String, String) {
    let app = args["app"].as_str().filter(|app| !app.is_empty()).map(PathBuf::from);
    let bundle = args["bundle_id"].as_str().filter(|id| !id.is_empty());
    match (step, app) {
        ("install", Some(app)) if !worktree.is_some_and(|worktree| sim::inside(worktree, &app)) => {
            ("install-other".into(), format!("Install {}", app.display()))
        },
        ("launch", _) if bundle.is_some_and(|bundle| Some(bundle) != own) => {
            ("launch-other".into(), format!("Open {}", bundle.unwrap_or_default()))
        },
        // A web link opens in Safari; any other scheme (prefs:, tel:, an app's own) can open
        // another app, so it asks every time.
        ("openurl", _) if !web_link(args["url"].as_str().unwrap_or_default()) => {
            ("launch-other".into(), format!("Open {}", args["url"].as_str().unwrap_or_default().trim()))
        },
        _ => ("use".into(), String::new()),
    }
}

fn web_link(url: &str) -> bool {
    let url = url.trim().to_ascii_lowercase();
    url.starts_with("https://") || url.starts_with("http://")
}

/// Where a step's screenshot goes: only its file name is kept, in the tab's own screenshot
/// folder, so a step can't write anywhere else.
fn screenshot_target(saves: Option<&Path>, out: &str) -> Result<PathBuf, String> {
    let saves = saves.ok_or("This Mobile tab has no folder to save screenshots in.")?;
    let name = Path::new(out).file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    let name = if name.is_empty() { "screenshot.png".to_string() } else { name };
    if !name.to_ascii_lowercase().ends_with(".png") {
        return Err(format!("{name}: a screenshot is saved as a .png file."));
    }
    Ok(saves.join(&name))
}

/// "The task asks…" reads "the task asks…" after "Why:".
/// Writes `bytes` at `target` without following a link: the folder must be a real folder, and
/// the file is made new beside it and renamed into place (a rename replaces a link, never
/// writes through it).
fn write_screenshot(target: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let folder = target.parent().ok_or("No folder for the screenshot.")?;
    std::fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let meta = std::fs::symlink_metadata(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    if !meta.is_dir() {
        return Err(format!("{}: won't save into a link.", folder.display()));
    }
    let name = target.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    let temp = folder.join(format!(".{name}.{}.part", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    let written = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, target)
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("{}: {error}", target.display()));
    }
    Ok(())
}

/// "The task asks…" reads "the task asks…" after "Why:".
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match (chars.next(), chars.clone().next()) {
        (Some(first), Some(second)) if first.is_uppercase() && !second.is_uppercase() => first.to_lowercase().chain(chars).collect(),
        _ => text.to_string(),
    }
}

async fn run(request: &Value, window: WindowHandle<Shell>, cx: &mut AsyncApp) -> Value {
    let step = request["step"].as_str().unwrap_or_default().to_string();
    let args = request["args"].clone();
    let found = window.update(cx, |shell, window, cx| {
        let (driver, dir) = shell.browser_driver(request)?;
        let view = shell.driver_simulator(driver.clone(), dir.as_deref(), window, cx)?;
        Ok::<_, String>((driver, dir, view))
    });
    let (driver, view) = match found {
        Ok(Ok((driver, _, view))) => (driver, view),
        Ok(Err(why)) => return reply("failed", why),
        Err(_) => return reply("failed", "The Loomfox app is closing."),
    };
    let (dir, saves) = window
        .update(cx, |_, _, cx| {
            let view = view.read(cx);
            (view.worktree().map(Path::to_path_buf), view.saves().map(Path::to_path_buf))
        })
        .unwrap_or_default();
    // An app to install is resolved once, so the check and the install see the same bundle.
    let mut args = args;
    if let Some(app) = args["app"].as_str().filter(|app| !app.is_empty()) {
        match std::fs::canonicalize(app) {
            Ok(real) => args["app"] = json!(real),
            Err(error) => return reply("failed", format!("{app}: {error}")),
        }
    }
    // The tab lists the devices in the background when it opens.
    let deadline = Instant::now() + FIND;
    let (backend, devices) = loop {
        let ready = window.update(cx, |_, _, cx| view.read(cx).backend().zip(view.read(cx).devices())).ok().flatten();
        if let Some(ready) = ready {
            break ready;
        }
        if Instant::now() > deadline {
            return reply("failed", "The Loomfox simulator couldn't list the devices. Is Xcode installed?");
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    };
    let shown = window.update(cx, |_, _, cx| view.read(cx).device().cloned()).ok().flatten();
    let device = match pick(&devices, request["device"].as_str(), shown.as_ref()) {
        Ok(device) => device,
        Err(why) => return reply("failed", why),
    };
    if step == "list" {
        let holders = window.update(cx, |shell, _, cx| shell.simulator_holders(cx)).unwrap_or_default();
        let rows: Vec<Value> = devices
            .iter()
            .map(|device| {
                json!({ "name": device.name, "udid": device.udid, "runtime": device.runtime, "on": device.booted, "used_by": holders.get(&device.udid) })
            })
            .collect();
        let text = devices
            .iter()
            .map(|device| {
                let on = if device.booted { " · on" } else { "" };
                let holder = holders.get(&device.udid).map(|name| format!(" · {name} is using it")).unwrap_or_default();
                format!("{} ({}){on}{holder}  {}", device.name, device.runtime, device.udid)
            })
            .collect::<Vec<_>>()
            .join("\n");
        return json!({ "status": "done", "message": text, "devices": rows });
    }
    let own = window.update(cx, |_, _, cx| view.read(cx).app().map(|app| app.bundle_id.clone())).ok().flatten();
    let (action, detail) = action(&step, &args, dir.as_deref(), own.as_deref());
    let gate_request = sim::Request {
        fox: driver.id().to_string(),
        task: driver.task.clone(),
        project: request["project"].as_str().filter(|project| !project.is_empty()).map(String::from),
        action,
        device: device.name.clone(),
        udid: device.udid.clone(),
        detail,
        why: request["why"].as_str().unwrap_or_default().trim().to_string(),
    };
    match sim::gate(&driver.company, &gate_request) {
        Err(why) => return reply("failed", why),
        Ok(Gate::Refused(why)) => return reply("refused", why),
        Ok(Gate::Waiting(item)) => {
            let _ = window.update(cx, |shell, _, cx| {
                shell.reload(cx);
                view.update(cx, |view, cx| {
                    view.show_waiting(device.clone(), cx);
                    if !view.live() {
                        view.log_note("Simulator is off", cx);
                    }
                });
                shell.sync_simulator_asks(cx);
            });
            let message = format!(
                "Waiting for the user's approval #{} to use the {} simulator. Do other work and run the step again once it's approved.",
                item.n, device.name
            );
            return json!({ "status": "waiting", "message": message, "approval": item.n });
        },
        Ok(Gate::Go { .. }) => {},
    }
    let started = window.update(cx, |_, _, cx| view.update(cx, |view, cx| view.bot_step(cx)));
    match started {
        Ok(Ok(())) => {},
        Ok(Err(why)) => return reply("refused", why),
        Err(_) => return reply("failed", "The Loomfox app is closing."),
    }
    // The device shows in the tab before anything happens on it.
    let showing = window.update(cx, |_, _, cx| {
        view.update(cx, |view, cx| {
            let here = view.device().is_some_and(|shown| shown.udid == device.udid) && view.live();
            if !here {
                view.choose(device.clone(), cx);
            }
        })
    });
    if showing.is_err() {
        return reply("failed", "The Loomfox app is closing.");
    }
    let deadline = Instant::now() + BOOT;
    while !window.update(cx, |_, _, cx| view.read(cx).live()).unwrap_or(true) {
        if Instant::now() > deadline {
            return reply("failed", format!("The {} simulator didn't start in time.", device.name));
        }
        cx.background_executor().timer(Duration::from_millis(200)).await;
    }
    let _ = window.update(cx, |shell, _, cx| shell.sync_simulator_holders(cx));
    let outcome = act(&step, &args, &driver, dir.as_deref(), saves.as_deref(), &device, &backend, &view, window, cx).await;
    let logs: Vec<Value> = window
        .update(cx, |_, _, cx| view.read(cx).log_tail(LOG_LINES))
        .unwrap_or_default()
        .into_iter()
        .map(|line| json!({ "time": line.time, "text": line.text, "level": format!("{:?}", line.level).to_lowercase() }))
        .collect();
    match outcome {
        Ok((message, mut extra)) => {
            extra["status"] = json!("done");
            extra["message"] = json!(message);
            extra["logs"] = json!(logs);
            extra
        },
        Err(why) => json!({ "status": "failed", "message": why, "logs": logs }),
    }
}

/// Takes `step` on `device` in the bot's tab, with a row in its step list.
#[allow(clippy::too_many_arguments)]
async fn act(
    step: &str,
    args: &Value,
    driver: &Driver,
    worktree: Option<&Path>,
    saves: Option<&Path>,
    device: &Device,
    backend: &Arc<dyn Backend>,
    view: &Entity<SimulatorView>,
    window: WindowHandle<Shell>,
    cx: &mut AsyncApp,
) -> Result<(String, Value), String> {
    let num = |key: &str| args[key].as_f64().map(|n| n as f32);
    let text = |key: &str| args[key].as_str().unwrap_or_default().to_string();
    let udid = device.udid.clone();
    let row = |text: String, detail: Option<String>, cx: &mut AsyncApp| {
        window
            .update(cx, |_, _, cx| {
                view.update(cx, |view, cx| view.push_step(text, detail, cx))
            })
            .unwrap_or_default()
    };
    let finish = |ix: usize, outcome: Result<Option<String>, String>, cx: &mut AsyncApp| {
        let _ = window.update(cx, |_, _, cx| view.update(cx, |view, cx| view.finish_step(ix, outcome, cx)));
    };
    let background = |job: Work, cx: &mut AsyncApp| {
        let backend = backend.clone();
        cx.background_executor().spawn(async move { job(backend) })
    };
    match step {
        "boot" => {
            let ix = row(format!("Started the {}", device.name), None, cx);
            finish(ix, Ok(Some(device.runtime.clone())), cx);
            Ok((format!("The {} simulator is on and shows in the Mobile tab.", device.name), json!({ "udid": udid })))
        },
        "screenshot" => {
            let out = screenshot_target(saves, &text("out"))?;
            let ix = row("Took a screenshot".into(), None, cx);
            let target = out.clone();
            let done = background(
                Box::new(move |backend| {
                    let bytes = backend.screenshot(&udid)?;
                    write_screenshot(&target, &bytes)?;
                    Ok(json!({ "path": target }))
                }),
                cx,
            )
            .await;
            finish(ix, done.as_ref().map(|_| out.file_name().map(|name| name.to_string_lossy().to_string())).map_err(Clone::clone), cx);
            done.map(|extra| (format!("Saved {}", out.display()), extra))
        },
        "tap" => {
            let point = (num("x").unwrap_or_default(), num("y").unwrap_or_default());
            let ix = row(format!("Tapping at {}, {}", point.0.round(), point.1.round()), None, cx);
            let done = background(
                Box::new(move |backend| {
                    let label = backend.describe_point(&udid, point).unwrap_or_default();
                    backend.input(&udid, &Input::Tap { x: point.0, y: point.1 })?;
                    Ok(json!({ "label": label }))
                }),
                cx,
            )
            .await;
            let label = done.as_ref().ok().and_then(|extra| extra["label"].as_str()).unwrap_or_default().to_string();
            let _ = window.update(cx, |_, _, cx| {
                view.update(cx, |view, cx| {
                    if done.is_ok() {
                        view.bot_touch(point, label.clone(), cx);
                        let words = if label.is_empty() { format!("Tapped at {}, {}", point.0.round(), point.1.round()) } else { format!("Tapped {label}") };
                        view.rename_step(ix, words, cx);
                    }
                })
            });
            finish(ix, done.as_ref().map(|_| None).map_err(Clone::clone), cx);
            done.map(|extra| (if label.is_empty() { "Tapped.".to_string() } else { format!("Tapped {label}.") }, extra))
        },
        "swipe" => {
            let from = (num("x1").unwrap_or_default(), num("y1").unwrap_or_default());
            let to = (num("x2").unwrap_or_default(), num("y2").unwrap_or_default());
            let secs = num("secs").unwrap_or(0.3);
            let ix = row("Swiped".into(), None, cx);
            let done = background(
                Box::new(move |backend| backend.input(&udid, &Input::Swipe { from, to, secs }).map(|_| json!({}))),
                cx,
            )
            .await;
            finish(ix, done.as_ref().map(|_| None).map_err(Clone::clone), cx);
            done.map(|extra| ("Swiped.".to_string(), extra))
        },
        "type" => {
            let typed = text("text");
            let shown: String = typed.chars().take(40).collect();
            let ix = row("Typing".into(), Some(shown), cx);
            let done = background(Box::new(move |backend| backend.input(&udid, &Input::Text(typed)).map(|_| json!({}))), cx).await;
            let _ = window.update(cx, |_, _, cx| view.update(cx, |view, cx| view.rename_step(ix, "Typed".into(), cx)));
            finish(ix, done.as_ref().map(|_| None).map_err(Clone::clone), cx);
            done.map(|extra| ("Typed.".to_string(), extra))
        },
        "button" => {
            let name = text("name");
            let button = Button::parse(&name).ok_or_else(|| format!("No button {name}. Buttons: home, lock, side, siri."))?;
            let ix = row(format!("Pressed {}", name.to_lowercase()), None, cx);
            let done = background(Box::new(move |backend| backend.input(&udid, &Input::Button(button)).map(|_| json!({}))), cx).await;
            finish(ix, done.as_ref().map(|_| None).map_err(Clone::clone), cx);
            done.map(|extra| (format!("Pressed {}.", name.to_lowercase()), extra))
        },
        "openurl" => {
            let url = text("url");
            if url.trim().is_empty() {
                return Err("Give the link to open.".into());
            }
            let ix = row("Opened a link".into(), Some(url.clone()), cx);
            let link = url.clone();
            let done = background(Box::new(move |backend| backend.open_url(&udid, &link).map(|_| json!({}))), cx).await;
            finish(ix, done.as_ref().map(|_| Some(url.clone())).map_err(Clone::clone), cx);
            done.map(|extra| (format!("Opened {url}."), extra))
        },
        "install" => {
            let app = args["app"].as_str().filter(|app| !app.is_empty()).map(PathBuf::from);
            let project = window.update(cx, |_, _, cx| view.read(cx).project().cloned()).ok().flatten();
            let branch = driver_branch(driver, window, cx).unwrap_or_else(|| "this worktree".into());
            let derived = worktree.map(crate::shell::organisms::simulator::derived_dir);
            let ix = row(if app.is_some() { "Installing an app".into() } else { "Building and installing".into() }, None, cx);
            let done = background(
                Box::new(move |backend| {
                    let built = match app {
                        Some(app) => app,
                        None => {
                            let project = project.ok_or("There is no Xcode project in this worktree to build. Give one with --app.")?;
                            let derived = derived.ok_or("This session has no worktree to build from.")?;
                            backend.build(&project, &udid, &derived)?
                        },
                    };
                    let info = backend.app_info(&built)?;
                    backend.install(&udid, &built)?;
                    Ok(json!({ "bundle_id": info.bundle_id, "name": info.name, "version": info.version, "executable": info.executable }))
                }),
                cx,
            )
            .await;
            let info = done.as_ref().ok().map(|extra| sim::AppInfo {
                bundle_id: extra["bundle_id"].as_str().unwrap_or_default().into(),
                name: extra["name"].as_str().unwrap_or_default().into(),
                version: extra["version"].as_str().unwrap_or_default().into(),
                executable: extra["executable"].as_str().unwrap_or_default().into(),
            });
            if let Some(info) = info.clone() {
                let _ = window.update(cx, |_, _, cx| {
                    view.update(cx, |view, cx| {
                        view.rename_step(ix, format!("Built and installed {}", info.name), cx);
                        view.set_app(info, cx);
                    })
                });
            }
            let detail = info.as_ref().map(|info| format!("{} debug from {branch}", info.version).trim().to_string());
            finish(ix, done.as_ref().map(|_| detail).map_err(Clone::clone), cx);
            done.map(|extra| (format!("Installed {}. Launch it with `loomfox simulator launch`.", extra["bundle_id"].as_str().unwrap_or_default()), extra))
        },
        "launch" => {
            let shown = window.update(cx, |_, _, cx| view.read(cx).app().cloned()).ok().flatten();
            let bundle = args["bundle_id"].as_str().filter(|id| !id.is_empty()).map(String::from).or_else(|| shown.as_ref().map(|app| app.bundle_id.clone()));
            let bundle = bundle.ok_or("Which app? Give its bundle id, or install it from the worktree first.")?;
            let ix = row(format!("Launched {}", shown.as_ref().filter(|app| app.bundle_id == bundle).map(|app| app.name.clone()).unwrap_or_else(|| bundle.clone())), None, cx);
            let id = bundle.clone();
            let done = background(Box::new(move |backend| backend.launch(&udid, &id).map(|_| json!({}))), cx).await;
            if done.is_ok()
                && let Some(app) = shown.filter(|app| app.bundle_id == bundle)
            {
                let _ = window.update(cx, |_, _, cx| view.update(cx, |view, cx| view.stream_logs(app.executable.clone(), cx)));
            }
            finish(ix, done.as_ref().map(|_| None).map_err(Clone::clone), cx);
            done.map(|extra| (format!("Launched {bundle}. Its log is in the answer to every step."), extra))
        },
        other => Err(format!("`loomfox simulator` has no step {other}.")),
    }
}

/// The branch of the bot's task row, for "0.4 debug from fern/booking-form".
fn driver_branch(driver: &Driver, window: WindowHandle<Shell>, cx: &mut AsyncApp) -> Option<String> {
    window
        .update(cx, |shell, _, _| {
            let company = shell.companies.iter().find(|company| company.path == driver.company)?;
            let row = company.rows.iter().find(|row| driver.task.is_some() && row.task.as_ref().map(|task| &task.key) == driver.task.as_ref())?;
            Some(row.label.clone())
        })
        .ok()
        .flatten()
}

impl Shell {
    /// The driver's Mobile tab, made if it has none: a bot's in the row of its task (else its
    /// own row), yours in the You row of `dir`.
    pub(in crate::shell) fn driver_simulator(
        &mut self,
        driver: Driver,
        dir: Option<&Path>,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Result<Entity<SimulatorView>, String> {
        let existing = self.tab_sets.values().flat_map(|set| set.tabs()).filter_map(OpenTab::simulator).find(|view| {
            view.read(cx).driver().is_some_and(|own| own.company == driver.company && own.fox == driver.fox)
        });
        if let Some(view) = existing.cloned() {
            view.update(cx, |view, _| view.set_task(driver.task.clone()));
            return Ok(view);
        }
        let company = self.companies.iter().find(|company| company.path == driver.company).ok_or("That company isn't open.")?;
        let row = match driver.fox.as_deref() {
            Some(fox) => company
                .rows
                .iter()
                .find(|row| driver.task.is_some() && row.task.as_ref().map(|task| &task.key) == driver.task.as_ref())
                .or_else(|| company.rows.iter().find(|row| row.fox.as_deref() == Some(fox))),
            None => you_row(&company.rows, dir),
        }
        .or_else(|| company.rows.first())
        .ok_or("The company has no project to hold a Mobile tab.")?;
        let path = row.path.clone();
        let project = company.projects.get(row.project).map(|project| project.path.clone());
        // A bot builds from its own row's folder, worked out here; a folder named in the request
        // is only trusted for your own sessions.
        let own = row.exists.then(|| row.path.clone());
        let folder = if driver.fox.is_some() { own } else { dir.map(Path::to_path_buf).or(own) };
        let place = Place::for_row(row, project.as_deref(), folder);
        let portrait = driver.fox.as_deref().and_then(|fox| company.profile(fox)).and_then(|profile| profile.portrait.clone());
        let fox = driver.fox.clone();
        let view = cx.new(|cx| SimulatorView::for_bot(driver, portrait, place, window, cx));
        cx.observe(&view, |this, _, cx| {
            this.sync_simulator_holders(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(&view, |this, view, answer: &SimAnswer, cx| {
            let Some(company) = view.read(cx).driver().map(|driver| driver.company) else { return };
            let SimAnswer(n, scope) = *answer;
            this.answer_simulator(company, n, scope, cx);
        })
        .detach();
        self.push_tab(&path, OpenTab { tab: Tab::Simulator(view.clone()), fox, name: None }, cx);
        self.sync_simulator_asks(cx);
        cx.notify();
        Ok(view)
    }

    /// Your answer on simulator approval `n`: Allow for this task or Allow once (`scope`), or
    /// Don't allow (None). Only the user's click calls this.
    pub(in crate::shell) fn answer_simulator(&mut self, company: PathBuf, n: u32, scope: Option<Scope>, cx: &mut gpui::Context<Self>) {
        // A press too soon after the last decision is dropped before the scope is written.
        if !self.co.nyd.decisions.ready(crate::shell::pages::approval_detail::now_ms()) {
            return;
        }
        match scope {
            Some(scope) => {
                if let Err(why) = approval::get(&company, &n.to_string()).and_then(|item| approval::set_simulator_scope(&item, scope)) {
                    self.co.error = Some(why);
                    cx.notify();
                    return;
                }
                self.decide_in(company, n, Status::Approved, None, cx);
            },
            None => self.decide_in(company, n, Status::Declined, None, cx),
        }
        self.sync_simulator_asks(cx);
        cx.notify();
    }

    /// Which bot drives which device (udid → name), from the Mobile tabs bots drive.
    pub(in crate::shell) fn simulator_holders(&self, cx: &App) -> HashMap<String, String> {
        self.tab_sets
            .values()
            .flat_map(|set| set.tabs())
            .filter_map(OpenTab::simulator)
            .filter_map(|view| {
                let view = view.read(cx);
                let bot = view.control().bot()?;
                Some((view.device()?.udid.clone(), bot.to_string()))
            })
            .collect()
    }

    /// Shows in every Mobile tab's device list which bot uses which device.
    pub(in crate::shell) fn sync_simulator_holders(&mut self, cx: &mut gpui::Context<Self>) {
        let holders = self.simulator_holders(cx);
        let views: Vec<Entity<SimulatorView>> =
            self.tab_sets.values().flat_map(|set| set.tabs()).filter_map(OpenTab::simulator).cloned().collect();
        for view in views {
            let mine = view.read(cx).device().map(|device| device.udid.clone());
            // A tab doesn't say its own device is in use by itself.
            let others = holders.iter().filter(|(udid, _)| Some(*udid) != mine.as_ref()).map(|(udid, name)| (udid.clone(), name.clone())).collect();
            view.update(cx, |view, cx| view.set_holders(others, cx));
        }
    }

    /// Puts each bot's waiting simulator approval on its Mobile tab, as the card over the stage.
    pub(in crate::shell) fn sync_simulator_asks(&mut self, cx: &mut gpui::Context<Self>) {
        let now = loomfox_core::time::now_secs();
        let views: Vec<Entity<SimulatorView>> =
            self.tab_sets.values().flat_map(|set| set.tabs()).filter_map(OpenTab::simulator).cloned().collect();
        for view in views {
            let Some(driver) = view.read(cx).driver().filter(|driver| driver.fox.is_some()) else { continue };
            let app = view.read(cx).app().map(|app| app.name.clone()).or_else(|| view.read(cx).project().map(crate::shell::organisms::simulator::project_name));
            let asking = self.companies.iter().find(|company| company.path == driver.company).and_then(|company| {
                let item = company
                    .home
                    .approvals
                    .iter()
                    .filter(|item| item.kind == Kind::Simulator && item.waiting(now) && item.task == driver.task)
                    .filter(|item| item.simulator.as_ref().is_some_and(|ask| ask.fox == driver.id()))
                    .min_by_key(|item| item.n)?;
                let ask = item.simulator.as_ref()?;
                let row = company.rows.iter().find(|row| row.task.is_some() && row.task.as_ref().map(|task| &task.key) == item.task.as_ref());
                let place = row.and_then(|row| row.task.as_ref().map(|task| format!("For \u{201c}{}\u{201d} in {}", task.title, row.label)));
                let reask = sim::reasks(&ask.action);
                let name = &driver.name;
                let device = if ask.device.is_empty() { "the".to_string() } else { format!("the {}", ask.device) };
                let (heading, will) = if reask {
                    let what = if ask.detail.is_empty() { item.title.clone() } else { ask.detail.clone() };
                    (format!("{name} wants to {}", lower_first(&what)), vec![what])
                } else {
                    let app = app.clone().map(|app| format!("Build and install {app} from this worktree")).unwrap_or_else(|| "Build and install its app from this worktree".into());
                    (format!("{name} wants to use {device} simulator"), vec![format!("Start {device} simulator"), app, "Tap, type and take screenshots in it".into()])
                };
                Some(Asking { n: item.n, heading, place, will, reask, why: lower_first(&ask.why) })
            });
            view.update(cx, |view, cx| view.set_asking(asking, cx));
        }
    }
}

/// Screenshot runs (`LOOMFOX_SCREENSHOT_SIM_BOT=fern|boot|tap 200 400`): the bot with that id
/// takes the steps through the same path as `loomfox simulator`, for its task in the shown
/// company. `allow` answers its waiting approval "Allow for this task", as your click does;
/// `take` takes over.
#[cfg(feature = "screenshot")]
pub async fn screenshot_bot(window: WindowHandle<Shell>, spec: &str, cx: &mut AsyncApp) {
    let mut parts = spec.split('|');
    let fox = parts.next().unwrap_or_default().to_string();
    let found = window.update(cx, |shell, _, _| {
        let company = shell.current_company()?;
        let row = company.rows.iter().find(|row| row.fox.as_deref() == Some(fox.as_str()) && row.task.is_some())?;
        Some((company.path.clone(), row.task.as_ref()?.key.clone(), row.path.clone()))
    });
    let Ok(Some((company, task, dir))) = found else {
        eprintln!("loomfox: no task row for {fox}");
        return;
    };
    for step in parts {
        let (name, rest) = step.split_once(' ').unwrap_or((step, ""));
        let numbers: Vec<f64> = rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        let args = match name {
            "tap" => json!({ "x": numbers.first(), "y": numbers.get(1) }),
            "openurl" => json!({ "url": rest }),
            "type" => json!({ "text": rest }),
            _ => json!({}),
        };
        if name == "allow" || name == "take" {
            let _ = window.update(cx, |shell, _, cx| {
                if name == "take" {
                    let views: Vec<Entity<SimulatorView>> = shell.tab_sets.values().flat_map(|set| set.tabs()).filter_map(OpenTab::simulator).cloned().collect();
                    for view in views {
                        view.update(cx, |view, cx| view.take_over_now(cx));
                    }
                    return;
                }
                let waiting = approval::list(&company).into_iter().filter(|item| item.kind == Kind::Simulator && item.status == Status::Pending).map(|item| item.n).max();
                if let Some(n) = waiting {
                    shell.answer_simulator(company.clone(), n, Some(Scope::Task), cx);
                }
            });
            continue;
        }
        let request = json!({
            "company": company, "worker": fox, "task": task, "dir": dir, "step": name, "args": args,
            "why": "The task asks to check the booking flow on a phone before review.",
        });
        let answer = run(&request, window, cx).await;
        eprintln!("loomfox: simulator {step}: {answer}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, udid: &str, booted: bool) -> Device {
        Device { udid: udid.into(), name: name.into(), runtime: "iOS 18.6".into(), booted }
    }

    #[test]
    fn a_step_finds_its_device_by_name_udid_or_what_shows() {
        let devices = [device("iPhone 16", "A", false), device("iPhone 16 Pro", "B", true), device("iPad Air", "C", false)];
        assert_eq!(pick(&devices, Some("iphone 16 pro"), None).unwrap().udid, "B");
        assert_eq!(pick(&devices, Some("C"), None).unwrap().udid, "C");
        assert_eq!(pick(&devices, Some("Air"), None).unwrap().udid, "C");
        assert!(pick(&devices, Some("Pixel"), None).is_err());
        assert_eq!(pick(&devices, None, Some(&devices[2])).unwrap().udid, "C");
        assert_eq!(pick(&devices, None, None).unwrap().udid, "B", "the one that is on");
        assert!(pick(&[], None, None).is_err());
    }

    #[test]
    fn an_app_from_outside_the_worktree_asks_every_time() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("fern-booking-form");
        std::fs::create_dir_all(worktree.join("build/Kitsune.app")).unwrap();
        std::fs::create_dir_all(dir.path().join("Other.app")).unwrap();
        let inside = json!({ "app": worktree.join("build/Kitsune.app") });
        let outside = json!({ "app": dir.path().join("Other.app") });
        assert_eq!(action("install", &inside, Some(&worktree), None).0, "use");
        assert_eq!(action("install", &json!({}), Some(&worktree), None).0, "use", "a build of the worktree's own project");
        let (other, detail) = action("install", &outside, Some(&worktree), None);
        assert_eq!(other, "install-other");
        assert!(detail.starts_with("Install ") && detail.ends_with("Other.app"));
        assert_eq!(action("install", &inside, None, None).0, "install-other", "no worktree, nothing is its own");
        assert_eq!(action("tap", &outside, Some(&worktree), None).0, "use");
    }

    #[test]
    fn opening_any_app_but_its_own_asks_every_time() {
        let own = Some("si.loomfox.kitsune");
        assert_eq!(action("launch", &json!({ "bundle_id": "si.loomfox.kitsune" }), None, own).0, "use");
        assert_eq!(action("launch", &json!({}), None, own).0, "use", "the tab's own app");
        assert_eq!(action("launch", &json!({ "bundle_id": "com.apple.Preferences" }), None, own).0, "launch-other");
        assert_eq!(action("launch", &json!({ "bundle_id": "si.loomfox.kitsune" }), None, None).0, "launch-other", "nothing built yet");
    }

    #[test]
    fn only_a_web_link_opens_without_asking() {
        assert_eq!(action("openurl", &json!({ "url": "https://loomfox.si" }), None, None).0, "use");
        assert_eq!(action("openurl", &json!({ "url": "prefs:root=Privacy" }), None, None).0, "launch-other");
        let (other, detail) = action("openurl", &json!({ "url": "kitsune://book?date=2026-12-18" }), None, None);
        assert_eq!((other.as_str(), detail.as_str()), ("launch-other", "Open kitsune://book?date=2026-12-18"));
    }

    #[test]
    fn a_screenshot_replaces_a_link_rather_than_writing_through_it() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere.txt");
        std::fs::write(&elsewhere, "keep").unwrap();
        let saves = dir.path().join("saves");
        std::fs::create_dir(&saves).unwrap();
        let target = saves.join("shot.png");
        std::os::unix::fs::symlink(&elsewhere, &target).unwrap();
        write_screenshot(&target, b"png").unwrap();
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "keep");
        assert_eq!(std::fs::read(&target).unwrap(), b"png");
        assert!(!std::fs::symlink_metadata(&target).unwrap().file_type().is_symlink());
    }

    #[test]
    fn a_screenshot_stays_in_the_tabs_folder() {
        let saves = Path::new("/tmp/task-files");
        assert_eq!(screenshot_target(Some(saves), "/etc/../Users/x/.zshrc.png").unwrap(), saves.join(".zshrc.png"));
        assert_eq!(screenshot_target(Some(saves), "../../shot.png").unwrap(), saves.join("shot.png"));
        assert_eq!(screenshot_target(Some(saves), "").unwrap(), saves.join("screenshot.png"));
        assert!(screenshot_target(Some(saves), "/Users/x/.zshrc").is_err());
        assert!(screenshot_target(None, "shot.png").is_err());
    }

    #[test]
    fn why_reads_on_after_its_label() {
        assert_eq!(lower_first("The task asks to check the booking flow."), "the task asks to check the booking flow.");
        assert_eq!(lower_first("QA wants it"), "QA wants it");
        assert_eq!(lower_first(""), "");
    }
}
