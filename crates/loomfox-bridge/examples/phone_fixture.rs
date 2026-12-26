//! A made-up Loomfox for trying the phone apps against a real listener: four companies, four
//! bots, channels, DMs, tasks in every state, and a command, a folder request and a question
//! waiting on you. It prints a pairing code (and keeps showing a fresh one) until stopped.
//!
//! Nothing real runs: there is no session host, so a post or DM is kept and its bots are not
//! woken. Stand-in bots answer a post or DM of yours a moment later, so a thread moves.
//!
//! ```text
//! HOME=$scratch/home LOOMFOX_STATE_DIR=$scratch/state LOOMFOX_COMPUTER_NAME="MacBook Pro" \
//!   cargo run -p loomfox-bridge --example phone_fixture -- $scratch 127.0.0.1 [port]
//! ```
//!
//! It refuses to run unless HOME and LOOMFOX_STATE_DIR are inside the scratch folder it is given.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use loomfox_bridge::listen::{Config, Listener};
use loomfox_bridge::{NoEnv, store};
use loomfox_core::approval::{self, AccessRequest, NewAccessRequest};
use loomfox_core::channel::{self, NewChannel, Post};
use loomfox_core::fox::GOD;
use loomfox_core::task::{self, NewTask, TaskStatus};
use loomfox_core::workflow_chat::{self, Turn};

fn main() {
    let mut args = std::env::args().skip(1);
    let scratch = PathBuf::from(args.next().expect("usage: phone_fixture <scratch folder> [address] [port]"));
    let addr: std::net::IpAddr = args.next().unwrap_or_else(|| "127.0.0.1".into()).parse().expect("an IP address");
    // Another port when 7468 is taken: the pairing code carries it.
    let port: u16 = args.next().map(|port| port.parse().expect("a port")).unwrap_or(loomfox_bridge::proto::PORT);
    std::fs::create_dir_all(&scratch).unwrap();
    let scratch = scratch.canonicalize().unwrap();
    // It stands in for the app, whose own notes are vouched for.
    loomfox_core::channel::vouch_for_own_posts();
    for var in ["HOME", "LOOMFOX_STATE_DIR"] {
        let value = std::env::var(var).map(PathBuf::from).unwrap_or_default();
        std::fs::create_dir_all(&value).ok();
        let value = value.canonicalize().unwrap_or(value);
        assert!(value.starts_with(&scratch), "{var} must be inside {}: this runs on made-up data only", scratch.display());
    }
    let root = scratch.join("loomfox");
    if !root.exists() {
        build(&root);
    }
    let store = store::Store::new(scratch.join("bridge"));
    let config = Config { root: root.clone(), store, addrs: vec![addr], port, follow_network: false, tailnet: None, pause: None };
    let listener = Listener::start(config, NoEnv).expect("listen");
    eprintln!("listening on {:?}", listener.bound());
    let oc = root.join("globes/me/companies/oc");
    let mut seen = answered(&oc);
    let mut shown = SystemTime::UNIX_EPOCH;
    loop {
        if shown.elapsed().unwrap_or_default() > Duration::from_secs(9 * 60) {
            let (code, _) = listener.show_code().expect("a code");
            // The code is the only line on stdout, so a script can read it.
            println!("{code}");
            shown = SystemTime::now();
        }
        std::thread::sleep(Duration::from_secs(2));
        stand_ins(&oc, &mut seen);
    }
}

/// Posts and DM turns of yours already answered.
fn answered(co: &Path) -> Vec<String> {
    let mut seen: Vec<String> = channel::open(co).into_iter().flat_map(|channel| channel::posts(&channel)).filter(|post| post.by == GOD).map(|post| post.id).collect();
    for bot in ["mira", "nadia", "reed", "theo"] {
        seen.extend(workflow_chat::turns(co, bot).into_iter().filter(Turn::yours).map(|turn| format!("{bot}@{}", turn.ts)));
    }
    seen
}

/// A stand-in answer to each post or DM of yours not answered yet: the bot it called (or the
/// first of those an untagged post goes to) says it has it.
fn stand_ins(co: &Path, seen: &mut Vec<String>) {
    let Some(company) = loomfox_core::Company::open(co) else { return };
    for item in channel::open(co) {
        for post in channel::posts(&item) {
            if post.by != GOD || seen.contains(&post.id) {
                continue;
            }
            seen.push(post.id.clone());
            let named: Vec<String> = post.mentions.iter().filter(|id| *id != GOD && !id.starts_with('@')).cloned().collect();
            let who = if named.is_empty() { channel::everyone(&company, &item) } else { named };
            if let Some(bot) = who.first() {
                let name = company.foxes().into_iter().find(|fox| &fox.id == bot).map(|fox| fox.name).unwrap_or_default();
                let thread = post.thread.clone();
                let _ = channel::append_to(&item, &bot_post(bot, &name, "On it. I'll post here when it's done.", thread, 0));
            }
        }
    }
    for bot in ["mira", "nadia", "reed", "theo"] {
        for turn in workflow_chat::turns(co, bot) {
            let key = format!("{bot}@{}", turn.ts);
            if turn.yours() && !seen.contains(&key) {
                seen.push(key);
                let _ = workflow_chat::keep(co, bot, &Turn { ts: loomfox_core::time::now(), by: bot.into(), text: "Got it. I'll look now and tell you what I find.".into(), ..Turn::default() });
            }
        }
    }
}

fn ago(minutes: u64) -> String {
    loomfox_core::time::rfc3339(SystemTime::now() - Duration::from_secs(minutes * 60))
}

fn bot_post(by: &str, name: &str, text: &str, thread: Option<String>, minutes: u64) -> Post {
    let ts = ago(minutes);
    Post { id: format!("{ts}#{by}{}", text.len()), ts, by: by.into(), by_name: name.into(), text: text.into(), thread, ..Post::default() }
}

fn your_post(text: &str, minutes: u64, to_all: bool, mentions: &[&str]) -> Post {
    let ts = ago(minutes);
    Post { id: format!("{ts}#you"), ts, by: GOD.into(), by_name: "You".into(), text: text.into(), to_all, mentions: mentions.iter().map(|id| id.to_string()).collect(), ..Post::default() }
}

const BOTS: [(&str, &str, &str, &str); 4] = [("mira", "Mira", "Researcher", "claude"), ("nadia", "Nadia", "Designer", "claude"), ("reed", "Reed", "Lead", "claude"), ("theo", "Theo", "Engineer", "codex")];

fn company(root: &Path, id: &str, name: &str) -> PathBuf {
    let co = root.join("globes/me/companies").join(id);
    for (bot, bot_name, role, agent) in BOTS {
        let fox = co.join("foxes").join(bot);
        std::fs::create_dir_all(&fox).unwrap();
        let reports = if bot == "reed" { GOD } else { "reed" };
        std::fs::write(fox.join("fox.toml"), format!("name = \"{bot_name}\"\nrole = \"{role}\"\nreports_to = \"{reports}\"\nagent = \"{agent}\"\n")).unwrap();
    }
    std::fs::write(co.join("company.toml"), format!("name = \"{name}\"\n")).unwrap();
    co
}

fn project(co: &Path, id: &str) -> loomfox_core::Project {
    let dir = co.join("projects").join(id);
    std::fs::create_dir_all(dir.join("sessions")).unwrap();
    std::fs::write(dir.join("project.toml"), format!("name = \"{id}\"\nkind = \"folder\"\n")).unwrap();
    loomfox_core::Company::open(co).unwrap().projects().into_iter().find(|project| project.id == id).unwrap()
}

fn make(project: &loomfox_core::Project, title: &str, body: &str, fox: &str, status: TaskStatus) -> task::Task {
    let made = task::create(project, &NewTask { title: title.into(), body: body.into(), fox: Some(fox.into()), by: Some(GOD.into()), ..NewTask::default() }).unwrap();
    if status == TaskStatus::Todo { made } else { task::set_status(project, &made, status).unwrap() }
}

fn event(co: &Path, verb: &str, task: &task::Task, by: &str, minutes: u64) {
    let event = loomfox_core::activity::Event { ts: ago(minutes), by: by.into(), verb: verb.into(), task: task.id.clone(), title: Some(task.title.clone()), fox: task.fox.clone(), ..Default::default() };
    loomfox_core::activity::append(co, &event);
}

fn build(root: &Path) {
    let oc = company(root, "oc", "Opensource contribution");
    let ks = company(root, "kitsune", "Kitsune Studio");
    company(root, "den", "Den Labs");
    company(root, "ember", "Ember Goods");

    // Tasks in every state, in two projects.
    let forge = project(&oc, "forge");
    let checklist = make(&forge, "Write a PR-readiness checklist", "One page every contributor reads before opening a PR: CLA, tests on a clean clone, PR template, who reviews.", "mira", TaskStatus::Doing);
    let checklist = {
        let file = checklist.file.clone().unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        // Reed reviews it.
        std::fs::write(&file, text.replacen("\n", "\nreviewer = \"reed\"\n", 1)).unwrap();
        task::get(&forge, &BOTS.iter().map(|bot| bot.0.to_string()).collect::<Vec<_>>(), &checklist.key).unwrap()
    };
    let biome = make(&forge, "Fix biome#7814", "The formatter drops a comment inside an empty object.", "theo", TaskStatus::Doing);
    let lint = make(&forge, "Port a lint rule to biome", "", "nadia", TaskStatus::Doing);
    let guide = make(&forge, "Write the contributor guide", "", "reed", TaskStatus::Review);
    make(&forge, "List repos that need a CLA", "", "mira", TaskStatus::Todo);
    // Its brief hides a right-to-left override: the phone shows its code and offers no Start.
    make(&forge, "Tidy the README", "Tidy it up\u{202E}lla eteled", "mira", TaskStatus::Todo);
    let shortlist = make(&forge, "Shortlist ten repos", "", "mira", TaskStatus::Done);
    let shop = project(&ks, "shop");
    let storefront = make(&shop, "Redo the storefront hero", "", "nadia", TaskStatus::Doing);
    event(&oc, "created", &checklist, GOD, 60);
    event(&oc, "started", &checklist, GOD, 50);
    event(&oc, "started", &biome, GOD, 40);
    event(&oc, "started", &lint, GOD, 30);
    event(&oc, "review", &guide, "reed", 90);
    event(&oc, "done", &shortlist, GOD, 60 * 20);

    // Mira and Nadia are working now.
    for (bot, task) in [("mira", &checklist), ("nadia", &lint)] {
        let session = forge.path.join("sessions").join(format!("{bot}.jsonl"));
        loomfox_core::dispatch::start(&oc, loomfox_core::dispatch::NewRun { project: &forge, task: task.id.clone(), worker: Some(bot.into()), by: Some(GOD.into()), goal: None, channel: None, agent: "claude".into(), session_id: format!("{bot}-1"), session_file: session }).unwrap();
    }

    // Channels: #general lists no members (every bot answers), #contribution, and the task's own.
    let general = channel::create(&oc, &NewChannel { name: "general".into(), ..NewChannel::default() }).unwrap();
    for post in [
        your_post("What’s left before the first PR goes out?", 6, true, &[]),
        bot_post("mira", "Mira", "The draft PR is open. It needs a review.", None, 5),
        bot_post("reed", "Reed", "I’ll review Mira’s PR once it’s up. Then it’s ready.", None, 2),
    ] {
        channel::append_to(&general, &post).unwrap();
    }
    let contribution = channel::create(&oc, &NewChannel { name: "contribution".into(), members: vec!["theo".into(), "reed".into()], ..NewChannel::default() }).unwrap();
    channel::append_to(&contribution, &bot_post("theo", "Theo", "biome#7814 first, unless you say otherwise.", None, 25)).unwrap();
    // Theo's question from his run, with the answers it offers: it waits in Needs you.
    let theo = loomfox_core::dispatch::start(&oc, loomfox_core::dispatch::NewRun { project: &forge, task: biome.id.clone(), worker: Some("theo".into()), by: Some(GOD.into()), goal: None, channel: None, agent: "codex".into(), session_id: "theo-1".into(), session_file: forge.path.join("sessions/theo.jsonl") }).unwrap();
    let company_oc = loomfox_core::Company::open(&oc).unwrap();
    channel::ask(
        &company_oc,
        &contribution,
        &loomfox_core::orchestrate::Sender::Run(Box::new(theo)),
        "Should I add a regression test before I open the PR?\n\nMy fix for biome#7814 passes the formatter tests. A regression test would take about 20 more minutes.",
        None,
        &["Add the test first".into(), "Open the PR now, test later".into()],
        &[],
    )
    .unwrap();
    let taskch = channel::create_for_task(&oc, &checklist, "forge", None, &["mira".into(), "reed".into()]).unwrap();
    for post in [
        your_post("Anything left before this can ship?", 12, true, &[]),
        bot_post("mira", "Mira", "The draft PR is open with the checklist and the template.", None, 11),
        bot_post("reed", "Reed", "Reviewing now. One wording fix, then I’ll approve.", None, 5),
    ] {
        channel::append_to(&taskch, &post).unwrap();
    }
    // A done task's channel: Archive it, or keep it.
    let donech = channel::create_for_task(&oc, &shortlist, "forge", None, &["mira".into()]).unwrap();
    for post in [your_post("Which ten made the list?", 40, true, &[]), bot_post("mira", "Mira", "Posted the shortlist in the task. Approved and done.", None, 25)] {
        channel::append_to(&donech, &post).unwrap();
    }
    // An archived channel, for Archived and Delete.
    let launch = channel::create(&oc, &NewChannel { name: "launch-week".into(), ..NewChannel::default() }).unwrap();
    channel::append_to(&launch, &your_post("Launch is done, thanks all.", 60 * 24 * 20, true, &[])).unwrap();
    channel::archive(&launch).unwrap();

    // DMs.
    for (bot, turns) in [
        ("mira", vec![(true, "Is the checklist ready for a PR?", 14), (false, "Almost. It’s written and committed. I need to push the branch, so I asked you on Needs you.", 13)]),
        ("nadia", vec![(false, "I posted the lint notes in OPN-4.", 12)]),
        ("reed", vec![(false, "The contributor guide is ready for your review.", 90)]),
    ] {
        for (yours, text, minutes) in turns {
            let turn = Turn { ts: ago(minutes), by: if yours { GOD.into() } else { bot.into() }, text: text.into(), ..Turn::default() };
            workflow_chat::keep(&oc, bot, &turn).unwrap();
        }
    }
    // Mira proposes two tasks; Make on the phone makes them, then Start starts them.
    workflow_chat::keep(&oc, "mira", &Turn { ts: ago(8), by: GOD.into(), text: "Good. Next, sort out the CLA list so we know which repos we can send PRs to.".into(), ..Turn::default() }).unwrap();
    let ask = |title: &str, bot: &str| loomfox_core::chat_actions::TaskAsk { title: title.into(), assignee: bot.into(), project: forge.id.clone(), ..Default::default() };
    let proposed = loomfox_core::chat_actions::Acted {
        // The note waits for the check: the card says so.
        proposed: vec![
            ask("Check CLA status for the 10 shortlisted repos", "mira"),
            loomfox_core::chat_actions::TaskAsk { waits_for: vec![0], ..ask("Draft a note for repos that need a CLA signed", "nadia") },
        ],
        ..Default::default()
    };
    let answer = Turn { ts: ago(7), by: "mira".into(), text: "That’s two jobs. I’d make these tasks in Opensource contribution:".into(), acted: Some(proposed), ..Turn::default() };
    workflow_chat::keep(&oc, "mira", &answer).unwrap();
    // Reed proposes one, for Edit and Not now.
    let proposed = loomfox_core::chat_actions::Acted { proposed: vec![ask("Review the contributor guide", "reed")], ..Default::default() };
    let answer = Turn { ts: ago(80), by: "reed".into(), text: "I can turn the guide review into a task for me.".into(), acted: Some(proposed), ..Turn::default() };
    workflow_chat::keep(&oc, "reed", &answer).unwrap();

    // A command request on the checklist task, and a folder request in Kitsune Studio.
    approval::ask_command(&oc, &approval::NewCommandAsk {
        fox: "mira".into(),
        name: "Mira".into(),
        agent: "Claude Code".into(),
        tool: "Bash".into(),
        input: serde_json::json!({ "command": "git push origin task/2-pr-checklist" }),
        target: "git push origin task/2-pr-checklist".into(),
        cwd: forge.path.display().to_string(),
        cwd_usual: true,
        place: "forge".into(),
        task: checklist.id.clone(),
        session: Some("mira-1".into()),
        wait_secs: 60 * 60 * 24,
        ..approval::NewCommandAsk::default()
    })
    .unwrap();
    let ask = AccessRequest {
        fox: "nadia".into(),
        agent: "Claude Code".into(),
        target: shop.path.join("storefront").display().to_string(),
        place: "shop".into(),
        why: "Claude Code asked to read and edit files there. This folder only, nothing above it.".into(),
        project: Some("shop".into()),
        task: storefront.id.clone(),
        ..AccessRequest::default()
    };
    approval::ask_folder(&ks, &NewAccessRequest { ask, name: "Nadia".into(), channel: None }).unwrap();
    // A command with more than its text: another folder, and settings beyond the command.
    approval::ask_command(&ks, &approval::NewCommandAsk {
        fox: "reed".into(),
        name: "Reed".into(),
        agent: "Claude Code".into(),
        tool: "Bash".into(),
        input: serde_json::json!({ "command": "npm publish", "timeout": 600000, "run_in_background": true }),
        target: "npm publish".into(),
        cwd: root.join("elsewhere/storefront-old").display().to_string(),
        cwd_usual: false,
        place: "shop".into(),
        session: Some("reed-1".into()),
        wait_secs: 60 * 60 * 24,
        ..approval::NewCommandAsk::default()
    })
    .unwrap();
}
