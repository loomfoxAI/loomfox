//! A dispatch: one agent session started on a task (or, with no worker, a session you own).
//! Numbers are unique per company so `dispatch:<n>` always resolves; each run's record lives in
//! its project's sessions folder, `sessions/runs/{n}.toml`, next to the session file.
//!
//! A worker can run several dispatches at once. Each gets a private copy of the worker's
//! MEMORY.md (`LOOMFOX_MEMORY`) and a snapshot of it as the merge base; [`merge_memory`] folds the
//! copy back at `done` with a three-way merge.

use crate::platform::RealPath;
use std::path::{Path, PathBuf};

use crate::{Project, time};

/// What a task's first prompt ends with: how its report gets back to whoever handed it out.
pub const FINISH: &str = "When the task is done, write a short report (what you did, what is left) to a file and run \
`loomfox done --report <file>`. That hands it back and tells whoever gave you this task; an answer only \
in this terminal reaches nobody.";

/// Where the next number is claimed: one empty folder per number, made with `create_dir`, so two
/// launches can never get the same one.
const CLAIMS: &str = ".dispatches";

/// What runs a dispatch's program.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Owner {
    /// `host` (a session host) or `app` (an app's own terminal).
    pub by: String,
    /// The pid of the host or app.
    pub pid: u32,
    /// The host's folder (`LOOMFOX_HOST_DIR`), canonical; None for an app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Run {
    pub n: u32,
    /// The project's id (folder name); empty for a run in a channel's own folder (a channel
    /// with no project, [`crate::channel::Channel::folder`]).
    pub project: String,
    /// The task's short id or key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The worker; None for a session you own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Who handed the work out (a worker id or GOD): `ask` goes there first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<u32>,
    /// The channel whose post woke it (a mention there), if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    pub agent: String,
    /// The session file's id and path (what the hooks are given).
    pub session_id: String,
    pub session_file: PathBuf,
    pub started: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// How it ended ([`crate::run_end::How::word`]): `done`, `exited`, `closed` (by you),
    /// `host_lost`, `folder_gone` or `spawn_failed`. None from before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_how: Option<String>,
    /// The worker's MEMORY.md when the run started, and the run's own copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_base: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<PathBuf>,
    /// Set by `done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_conflict: Option<PathBuf>,
    /// What runs its program ([`crate::run_end::claim`]): a session host (by folder and pid)
    /// or an app running it in its own terminal. Only that one's word, or its pid being gone,
    /// ends the run as lost ([`crate::run_end::reconcile`]). None: not started yet, or from
    /// before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<Owner>,
    /// The conversation its agent was started on, chosen by Loomfox at the launch (Claude
    /// Code's `--session-id`), or at a fresh start in its place: the only one it is ever
    /// resumed on. None: its agent takes no id at launch, or from before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// Why its session is never started again by itself nor by a click (its session file was
    /// changed by something other than Loomfox): kept here, where its agent can't undo it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_resumable: Option<String>,
    /// The first conversation id Loomfox's own hook reported for an agent that takes none at
    /// launch (Codex's thread id): resumed on only when you open its tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_conversation: Option<String>,
    /// Recorded since Loomfox keeps its conversation ids: false for a run from before, which is
    /// only ever resumed when you open its tab.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ids_kept: bool,
    /// The folder its tab was started in (a Code-mode row's, or its task's): the only one it
    /// starts again in. None: from before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// The SHA-256 (hex) of the token its agent was given at its launch (`LOOMFOX_HOOK_TOKEN`):
    /// only a hook that shows it reports for this run ([`hook_may_report`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_token: Option<String>,
    #[serde(skip)]
    pub file: PathBuf,
}

impl Run {
    pub fn handle(&self) -> String {
        format!("dispatch:{}", self.n)
    }

    /// A session of yours: no worker, and you started it (an agent tab in your row, or a task of
    /// yours). It stands where you stand when it sends (`orchestrate::needs_approval`), but it is
    /// never you: it keeps its own handle and name.
    pub fn is_yours(&self) -> bool {
        self.worker.is_none() && self.by.as_deref() == Some(crate::fox::GOD)
    }
}

pub fn runs_dir(project: &Project) -> PathBuf {
    project.sessions_dir().join("runs")
}

/// Claims the next dispatch number in `company`.
pub fn claim(company: &Path) -> Result<u32, String> {
    let dir = company.join(CLAIMS);
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut n = crate::subdirs(&dir).iter().filter_map(|(name, _)| name.parse::<u32>().ok()).max().unwrap_or(0) + 1;
    loop {
        match std::fs::create_dir(dir.join(n.to_string())) {
            Ok(()) => return Ok(n),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(error) => return Err(format!("{}: {error}", dir.display())),
        }
    }
}

/// What a new run needs.
pub struct NewRun<'a> {
    pub project: &'a Project,
    pub task: Option<String>,
    pub worker: Option<String>,
    pub by: Option<String>,
    pub goal: Option<u32>,
    pub channel: Option<String>,
    pub agent: String,
    pub session_id: String,
    pub session_file: PathBuf,
}

/// Records a run, with the worker's memory snapshot and private copy when it has a worker.
/// Where Loomfox's own launch records are kept: its state folder, never the company's.
const LAUNCH_DIRS: &str = "launch-dirs.json";

fn read_launch_dirs() -> serde_json::Map<String, serde_json::Value> {
    crate::git::state_file(LAUNCH_DIRS)
        .and_then(|file| crate::read_regular(&file))
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// The folder a bot's run with session file `session` was started in, kept by Loomfox at launch
/// in its own state ([`launch_dir`]). Never `/` or your home folder: too wide to say where a
/// call runs.
pub fn record_launch_dir(session: &Path, dir: &Path) -> Result<(), String> {
    let dir = dir.canonicalize().map_err(|error| format!("{}: {error}", dir.display()))?;
    let home = crate::platform::home().map(PathBuf::from).and_then(|home| home.canonicalize().ok());
    if dir.parent().is_none() || home.as_deref() == Some(dir.as_path()) {
        return Err(format!("{} is too wide a folder to launch in.", dir.display()));
    }
    let file = crate::git::state_file(LAUNCH_DIRS).ok_or("No folder for Loomfox's own settings: set HOME.")?;
    let mut all = read_launch_dirs();
    // Kept small: the latest few hundred launches.
    while all.len() >= 500 {
        let Some(first) = all.keys().next().cloned() else { break };
        all.remove(&first);
    }
    all.insert(session.to_string_lossy().into_owned(), serde_json::Value::String(dir.to_string_lossy().into_owned()));
    crate::approval::command::write_private(&file, &serde_json::Value::Object(all))
}

/// The folder Loomfox launched session `session` in ([`record_launch_dir`]), if it did.
pub fn launch_dir(session: &Path) -> Option<PathBuf> {
    read_launch_dirs().get(session.to_string_lossy().as_ref())?.as_str().map(PathBuf::from)
}

/// Which bot of which company Loomfox launched each session for, in its own state: the run
/// record in the company folder says so too, but the agent can rewrite that one.
const LAUNCH_BOTS: &str = "launch-bots.json";

fn read_launch_bots() -> serde_json::Map<String, serde_json::Value> {
    crate::git::state_file(LAUNCH_BOTS)
        .and_then(|file| crate::read_regular(&file))
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// Keeps, in Loomfox's own state, that session `session` is bot `fox`'s run in `company`.
pub fn record_launch_bot(session: &Path, company: &Path, fox: &str) -> Result<(), String> {
    let file = crate::git::state_file(LAUNCH_BOTS).ok_or("No folder for Loomfox's own settings: set HOME.")?;
    let mut all = read_launch_bots();
    while all.len() >= 500 {
        let Some(first) = all.keys().next().cloned() else { break };
        all.remove(&first);
    }
    let company = crate::approval::command::canonical(company);
    all.insert(session.to_string_lossy().into_owned(), serde_json::json!({ "company": company, "fox": fox }));
    crate::approval::command::write_private(&file, &serde_json::Value::Object(all))
}

/// The bot Loomfox launched session `session` for, if it launched it for one in `company`
/// ([`record_launch_bot`]).
pub fn launch_bot(session: &Path, company: &Path) -> Option<String> {
    let all = read_launch_bots();
    let entry = all.get(session.to_string_lossy().as_ref())?;
    (entry["company"].as_str() == Some(crate::approval::command::canonical(company).as_str()))
        .then(|| entry["fox"].as_str().filter(|fox| !fox.is_empty()).map(str::to_string))
        .flatten()
}

/// The connectors' servers Loomfox handed each session, in its own state
/// ([`crate::worker::SessionSetup::servers`]): what a connector's Always allow rule is checked
/// against, never what the company folder says now.
const LAUNCH_SERVERS: &str = "launch-servers.json";

fn read_launch_servers() -> serde_json::Map<String, serde_json::Value> {
    crate::git::state_file(LAUNCH_SERVERS)
        .and_then(|file| crate::read_regular(&file))
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// Keeps the servers session `session` of `company` was launched with, whether it may load
/// others (`user_setup`), and the config file written for the launch (`config`). A launch of
/// the same session before it had its own file: that one goes.
pub fn record_launch_servers(session: &Path, company: &Path, servers: &[crate::worker::LaunchServer], user_setup: bool, config: Option<&Path>) -> Result<(), String> {
    let file = crate::git::state_file(LAUNCH_SERVERS).ok_or("No folder for Loomfox's own settings: set HOME.")?;
    let _lock = crate::record_lock::RecordLock::take_last("launch-servers", "the session's connectors")?;
    let mut all = read_launch_servers();
    let key = session.to_string_lossy().into_owned();
    let mut gone: Vec<serde_json::Value> = all.remove(&key).into_iter().collect();
    while all.len() >= 500 {
        let Some(first) = all.keys().next().cloned() else { break };
        gone.extend(all.remove(&first));
    }
    let company = crate::approval::command::canonical(company);
    let config = config.map(|config| config.to_string_lossy().into_owned());
    all.insert(key, serde_json::json!({ "company": company, "servers": servers, "user_setup": user_setup, "config": config }));
    crate::approval::command::write_private(&file, &serde_json::Value::Object(all))?;
    for entry in gone {
        remove_config(&entry);
    }
    Ok(())
}

/// Removes the connectors' config file a launch record names, if it is one of Loomfox's own
/// (`mcp-….json` in its state folder): nothing else.
fn remove_config(entry: &serde_json::Value) {
    let Some(config) = entry["config"].as_str().map(PathBuf::from) else { return };
    let ours = crate::git::state_file(LAUNCH_SERVERS).and_then(|file| file.parent().map(Path::to_path_buf));
    let named = config.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("mcp-") && name.ends_with(".json"));
    if named && config.parent() == ours.as_deref() {
        let _ = std::fs::remove_file(&config);
    }
}

/// Removes connectors' config files (`mcp-….json`) in Loomfox's state that no session's record
/// names and that are older than `grace`: what a crash, a failed launch or an older version
/// left. A launch writes its file just before it records it, hence the grace.
pub fn sweep_launch_configs(grace: std::time::Duration) -> usize {
    let Some(file) = crate::git::state_file(LAUNCH_SERVERS) else { return 0 };
    let Some(dir) = file.parent() else { return 0 };
    let Ok(_lock) = crate::record_lock::RecordLock::take_last("launch-servers", "the session's connectors") else { return 0 };
    let named: std::collections::HashSet<String> = read_launch_servers().values().filter_map(|entry| entry["config"].as_str().map(str::to_string)).collect();
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut gone = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("mcp-") && name.ends_with(".json"));
        let old = entry.metadata().ok().filter(|meta| meta.is_file()).and_then(|meta| meta.modified().ok()).and_then(|at| at.elapsed().ok()).is_some_and(|age| age >= grace);
        if ours && old && !named.contains(path.to_string_lossy().as_ref()) && std::fs::remove_file(&path).is_ok() {
            gone += 1;
        }
    }
    gone
}

/// The session ended: the connectors' config file written for its launch goes. Its record
/// stays, so its pending requests still read what it was handed.
pub fn forget_launch_config(session: &Path) {
    let Some(file) = crate::git::state_file(LAUNCH_SERVERS) else { return };
    let Ok(_lock) = crate::record_lock::RecordLock::take_last("launch-servers", "the session's connectors") else { return };
    let mut all = read_launch_servers();
    let Some(entry) = all.get_mut(session.to_string_lossy().as_ref()) else { return };
    let old = entry.clone();
    entry["config"] = serde_json::Value::Null;
    if crate::approval::command::write_private(&file, &serde_json::Value::Object(all)).is_ok() {
        remove_config(&old);
    }
}

/// The servers Loomfox launched session `session` of `company` with, unless it may load
/// others too ([`record_launch_servers`]). None when it kept none.
pub fn launch_servers(session: &Path, company: &Path) -> Option<Vec<crate::worker::LaunchServer>> {
    let all = read_launch_servers();
    let entry = all.get(session.to_string_lossy().as_ref())?;
    if entry["company"].as_str() != Some(crate::approval::command::canonical(company).as_str()) || entry["user_setup"].as_bool() != Some(false) {
        return None;
    }
    serde_json::from_value(entry["servers"].clone()).ok()
}

pub fn start(company: &Path, new: NewRun) -> Result<Run, String> {
    let n = claim(company)?;
    let dir = runs_dir(new.project);
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let (memory_base, memory) = match &new.worker {
        Some(worker) => {
            let current = memory_file(company, worker);
            let text = crate::read_regular(&current).unwrap_or_default();
            let base = dir.join(format!("{n}.memory-base.md"));
            let copy = dir.join(format!("{n}.MEMORY.md"));
            crate::write_atomic(&base, text.as_bytes()).map_err(|error| format!("{}: {error}", base.display()))?;
            crate::write_atomic(&copy, text.as_bytes()).map_err(|error| format!("{}: {error}", copy.display()))?;
            (Some(base), Some(copy))
        },
        None => (None, None),
    };
    let run = Run {
        n,
        project: new.project.id.clone(),
        task: new.task,
        worker: new.worker,
        by: new.by,
        goal: new.goal,
        channel: new.channel,
        agent: new.agent,
        session_id: new.session_id,
        session_file: new.session_file,
        started: time::now(),
        ended: None,
        ended_how: None,
        owner: None,
        memory_base,
        memory,
        memory_conflict: None,
        conversation: None,
        not_resumable: None,
        reported_conversation: None,
        ids_kept: true,
        folder: None,
        hook_token: None,
        file: dir.join(format!("{n}.toml")),
    };
    save(&run)?;
    // Mail that waited for this worker while none of its runs was live.
    if let Some(worker) = &run.worker {
        crate::mail::hand_over(company, &crate::mail::Mailbox::Worker(worker.clone()), &crate::mail::Mailbox::Dispatch(n))?;
    }
    Ok(run)
}

/// Records `id` as the conversation the run whose session file is `session_file` was started
/// on (a launch's, or a fresh start's in its place). No run: nothing.
pub fn set_conversation(session_file: &Path, id: &str) -> Result<(), String> {
    let Some((_, mut run)) = by_session_file(session_file) else { return Ok(()) };
    run.conversation = Some(id.to_string());
    save(&run)
}

/// Records what a launch of the run whose session file is `session_file` was given: its folder
/// and its hook token (kept as its hash). No run: nothing.
pub fn set_launch(session_file: &Path, folder: &Path, hook_token: &str) -> Result<(), String> {
    let Some((_, mut run)) = by_session_file(session_file) else { return Ok(()) };
    run.folder = Some(folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf()));
    run.hook_token = Some(token_hash(hook_token));
    save(&run)
}

/// A new hook token: 32 random bytes, hex.
pub fn new_hook_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| format!("no randomness: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn token_hash(token: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(token.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether a hook may report for `run`: it shows the token its agent was given at the launch
/// (`token`), so it was started by that agent, not by another run's or by hand.
pub fn hook_may_report(run: &Run, token: Option<&str>) -> bool {
    match (&run.hook_token, token) {
        (Some(kept), Some(token)) => {
            let given = token_hash(token);
            // The same length always; compared in full.
            kept.len() == given.len() && kept.bytes().zip(given.bytes()).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
        },
        _ => false,
    }
}

/// Records `id` as the conversation the agent of the run whose session file is `session_file`
/// reported, the first one only (an agent that takes none at launch), when the hook shows that
/// run's token ([`hook_may_report`]). No run: nothing.
pub fn set_reported_conversation(session_file: &Path, id: &str, token: Option<&str>) -> Result<(), String> {
    let Some((_, mut run)) = by_session_file(session_file) else { return Ok(()) };
    if run.reported_conversation.is_some() || run.conversation.is_some() {
        return Ok(());
    }
    if !hook_may_report(&run, token) {
        return Err("not this run's agent: its conversation isn't kept".into());
    }
    run.reported_conversation = Some(id.to_string());
    save(&run)
}

/// Marks `run` never to be started again, by itself or by a click: `why`.
pub fn mark_not_resumable(run: &Run, why: &str) -> Result<(), String> {
    let mut run = read(&run.file).ok_or_else(|| format!("{} is gone", run.file.display()))?;
    run.not_resumable = Some(why.to_string());
    save(&run)
}

pub fn save(run: &Run) -> Result<(), String> {
    let text = toml::to_string(run).map_err(|error| error.to_string())?;
    crate::write_atomic(&run.file, text.as_bytes()).map_err(|error| format!("{}: {error}", run.file.display()))
}

/// The run recorded in `file`.
pub fn read(file: &Path) -> Option<Run> {
    let mut run: Run = toml::from_str(&crate::read_regular(file)?).ok()?;
    run.file = file.to_path_buf();
    Some(run)
}

/// Every run in `company`, oldest first: those of its projects, and those woken in a channel
/// with no project ([`crate::channel::Channel::folder`]).
pub fn list(company: &crate::Company) -> Vec<Run> {
    // Runs in a channel's own folder, and a bot's run for your direct message in its DM folder.
    let mut channels = crate::channel::list(&company.path).iter().map(crate::channel::Channel::folder).collect::<Vec<_>>();
    channels.extend(crate::workflow_chat::folders(&company.path));
    let mut runs: Vec<Run> = company
        .projects()
        .iter()
        .chain(&channels)
        .flat_map(|project| {
            crate::list_dir(&runs_dir(project))
                .into_iter()
                .filter(|entry| entry.path.clone().extension().is_some_and(|ext| ext == "toml"))
                .filter_map(|entry| read(&entry.path.clone()))
                .collect::<Vec<_>>()
        })
        .collect();
    runs.sort_by_key(|run| run.n);
    runs
}

pub fn get(company: &crate::Company, n: u32) -> Option<Run> {
    list(company).into_iter().find(|run| run.n == n)
}

fn canonical(path: &Path) -> PathBuf {
    path.real_path().unwrap_or_else(|_| path.to_path_buf())
}

/// The run a hook's session file belongs to. A session that isn't a dispatch (your own claude in
/// a terminal, say) has none. Paths are compared canonically (`/var` and `/private/var` are one).
pub fn for_session(company: &crate::Company, session_file: &Path) -> Option<Run> {
    let wanted = canonical(session_file);
    list(company).into_iter().find(|run| canonical(&run.session_file) == wanted)
}

/// Finds the company and run for a session file anywhere under `loomfox`.
pub fn find_session(loomfox: &crate::Loomfox, session_file: &Path) -> Option<(crate::Company, Run)> {
    let wanted = canonical(session_file);
    for globe in loomfox.globes() {
        for company in globe.companies() {
            // The session file is `{project}/sessions/{id}.jsonl`: only its own company is read.
            if !wanted.starts_with(canonical(&company.path)) {
                continue;
            }
            if let Some(run) = for_session(&company, &wanted) {
                return Some((company, run));
            }
        }
    }
    None
}

/// Removes the records of runs that ended more than `days` ago: `runs/{n}.toml` and its memory
/// snapshot and copy. A run whose memory clash isn't settled stays. Numbers are never reused (the
/// claims in `.dispatches/` stay), and session files stay: Spend reads them. Returns how many.
pub fn trim_ended(company: &crate::Company, days: u64) -> usize {
    let cutoff = crate::time::now_secs().saturating_sub(days * 86_400);
    let mut removed = 0;
    for run in list(company) {
        let old = run.ended.as_deref().and_then(crate::time::parse_rfc3339).is_some_and(|at| at < cutoff);
        if !old || run.memory_conflict.is_some() {
            continue;
        }
        let Some(dir) = run.file.parent() else { continue };
        if std::fs::remove_file(&run.file).is_ok() {
            removed += 1;
        }
        for file in [&run.memory_base, &run.memory].into_iter().flatten() {
            if file.parent() == Some(dir) {
                let _ = std::fs::remove_file(file);
            }
        }
    }
    removed
}

/// A tab's view of its session's mailbox, cheap to ask every few seconds: the run is looked up
/// once (and again only when the `runs/` folder changes); between changes only `new/` is counted.
#[derive(Debug, Default)]
pub struct MailWatch {
    runs_changed: Option<std::time::SystemTime>,
    found: Option<(PathBuf, u32, bool)>,
}

impl MailWatch {
    /// Messages waiting for the session in `session_file`; 0 when it isn't a running dispatch.
    pub fn waiting(&mut self, session_file: &Path) -> usize {
        let runs = session_file.parent().map(|dir| dir.join("runs"));
        let changed = runs.as_deref().and_then(|dir| std::fs::metadata(dir).ok()?.modified().ok());
        if changed.is_none() || changed != self.runs_changed {
            self.runs_changed = changed;
            self.found = by_session_file(session_file).map(|(company, run)| (company, run.n, run.ended.is_some()));
        }
        match &self.found {
            Some((company, n, false)) => crate::mail::waiting_count(company, &crate::mail::Mailbox::Dispatch(*n)),
            _ => 0,
        }
    }

    /// Whether the session is a dispatch still running, as last looked up.
    pub fn is_dispatch(&self) -> bool {
        matches!(self.found, Some((_, _, false)))
    }
}

/// The run and its company for a session file, found from the file's own folder
/// (`companies/{co}/projects/{p}/sessions/`), so a hook needs no Loomfox root. None for a
/// session that isn't a dispatch.
pub fn by_session_file(session_file: &Path) -> Option<(PathBuf, Run)> {
    let wanted = canonical(session_file);
    let sessions = wanted.parent()?;
    let company = sessions.parent()?.parent()?.parent()?.to_path_buf();
    let run = crate::list_dir(&sessions.join("runs"))
        .into_iter()
        .filter(|entry| entry.path.extension().is_some_and(|ext| ext == "toml"))
        .filter_map(|entry| read(&entry.path))
        .find(|run| canonical(&run.session_file) == wanted)?;
    Some((company, run))
}

pub fn memory_file(company: &Path, worker: &str) -> PathBuf {
    company.join("foxes").join(worker).join("memories").join("MEMORY.md")
}

/// How folding a run's memory back went.
#[derive(Debug, PartialEq, Eq)]
pub enum Merge {
    /// No worker, or the run never changed its copy.
    Nothing,
    Clean,
    /// The worker's MEMORY.md is untouched; the merged text with conflict markers is in the file.
    Conflict(PathBuf),
}

/// Three-way merge of the run's copy into the worker's MEMORY.md, against the snapshot taken when
/// the run started (`git merge-file`).
pub fn merge_memory(company: &Path, run: &mut Run) -> Result<Merge, String> {
    let (Some(worker), Some(base), Some(copy)) = (run.worker.clone(), run.memory_base.clone(), run.memory.clone()) else {
        return Ok(Merge::Nothing);
    };
    let base_text = crate::read_regular(&base).unwrap_or_default();
    let mine = crate::read_regular(&copy).unwrap_or_default();
    if mine == base_text {
        return Ok(Merge::Nothing);
    }
    let current_file = memory_file(company, &worker);
    let theirs = crate::read_regular(&current_file).unwrap_or_default();
    let merged = if theirs == base_text {
        Ok(mine)
    } else {
        // `git merge-file -p current base mine`: exit 0 clean, 1-127 the number of conflicts;
        // 128 and up is git failing (a fatal error), never a conflict. Run in the temporary
        // folder so a broken repository around the caller can't fail it.
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let paths = ["current", "base", "mine"].map(|name| dir.path().join(name));
        for (path, text) in paths.iter().zip([&theirs, &base_text, &mine]) {
            std::fs::write(path, text).map_err(|error| error.to_string())?;
        }
        let out = crate::platform::command("git")
            .args(["merge-file", "-p", "-L", "MEMORY.md now", "-L", "when the run started", "-L", "this run"])
            .args(&paths)
            .current_dir(dir.path())
            .output()
            .map_err(|error| format!("git merge-file: {error}"))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        match out.status.code() {
            Some(0) => Ok(text),
            Some(1..=127) => Err(text),
            _ => return Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        }
    };
    match merged {
        Ok(text) => {
            if let Some(parent) = current_file.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            crate::write_atomic(&current_file, text.as_bytes()).map_err(|error| error.to_string())?;
            Ok(Merge::Clean)
        },
        Err(text) => {
            let file = run.file.with_file_name(format!("{}.memory-conflict.md", run.n));
            crate::write_atomic(&file, text.as_bytes()).map_err(|error| error.to_string())?;
            run.memory_conflict = Some(file.clone());
            save(run)?;
            Ok(Merge::Conflict(file))
        },
    }
}

/// Runs whose memory still has to be merged by hand.
pub fn conflicts(company: &crate::Company) -> Vec<Run> {
    list(company).into_iter().filter(|run| run.memory_conflict.as_ref().is_some_and(|file| file.is_file())).collect()
}

/// Settles a conflict: `keep_run` writes the run's copy over MEMORY.md, else MEMORY.md stays.
pub fn resolve_conflict(company: &Path, run: &mut Run, keep_run: bool) -> Result<(), String> {
    let Some(file) = run.memory_conflict.take() else { return Ok(()) };
    if keep_run
        && let (Some(worker), Some(copy)) = (&run.worker, &run.memory)
    {
        let text = crate::read_regular(copy).unwrap_or_default();
        crate::write_atomic(&memory_file(company, worker), text.as_bytes()).map_err(|error| error.to_string())?;
    }
    let _ = std::fs::remove_file(file);
    save(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::{Kind, Mailbox, NewMail, post};

    fn fixture() -> (tempfile::TempDir, crate::Company, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("companies/co");
        let sessions = company.join("projects/p/sessions");
        std::fs::create_dir_all(sessions.join("runs")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        (dir, crate::Company::open(&company).unwrap(), sessions)
    }

    fn saved(sessions: &Path, n: u32, ended: Option<&str>, conflict: bool) -> Run {
        let file = sessions.join(format!("s{n}.jsonl"));
        std::fs::write(&file, "").unwrap();
        let runs = sessions.join("runs");
        let base = runs.join(format!("{n}.memory-base.md"));
        std::fs::write(&base, "").unwrap();
        let run = Run {
            n,
            project: "p".into(),
            task: None,
            worker: Some("sam".into()),
            by: None,
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: format!("s{n}"),
            session_file: file,
            started: String::new(),
            ended: ended.map(str::to_string),
            ended_how: None,
            owner: None,
            memory_base: Some(base),
            memory: None,
            memory_conflict: conflict.then(|| runs.join(format!("{n}.conflict.md"))),
            conversation: None,
            not_resumable: None,
            reported_conversation: None,
            ids_kept: false,
            folder: None,
            hook_token: None,
            file: runs.join(format!("{n}.toml")),
        };
        save(&run).unwrap();
        run
    }

    #[test]
    fn only_old_settled_runs_are_trimmed() {
        let (_dir, company, sessions) = fixture();
        let old = saved(&sessions, 1, Some("2020-01-01T00:00:00Z"), false);
        let clash = saved(&sessions, 2, Some("2020-01-01T00:00:00Z"), true);
        let recent = saved(&sessions, 3, Some(&crate::time::now()), false);
        let running = saved(&sessions, 4, None, false);
        assert_eq!(trim_ended(&company, 90), 1);
        assert!(!old.file.exists() && !old.memory_base.as_ref().unwrap().exists());
        assert!(old.session_file.exists(), "Spend still reads the session");
        for kept in [&clash, &recent, &running] {
            assert!(kept.file.exists());
        }
    }

    #[test]
    fn a_tab_counts_its_mail_and_notices_its_run_ending() {
        let (_dir, company, sessions) = fixture();
        let mut run = saved(&sessions, 5, None, false);
        let mut watch = MailWatch::default();
        assert_eq!(watch.waiting(&run.session_file), 0);
        assert!(watch.is_dispatch());
        let mail = || NewMail {
            from: "GOD".into(),
            from_name: "You".into(),
            to: "dispatch:5".into(),
            kind: Kind::Message,
            subject: String::new(),
            body: "hi".into(),
            reply_to: None,
            task: None,
            interrupt: false,
            about: None,
        };
        post(&company.path, &Mailbox::Dispatch(5), mail()).unwrap();
        post(&company.path, &Mailbox::Dispatch(5), mail()).unwrap();
        assert_eq!(watch.waiting(&run.session_file), 2);
        // The run ends: saving its record changes runs/, and the tab stops counting.
        std::thread::sleep(std::time::Duration::from_millis(20));
        run.ended = Some(crate::time::now());
        save(&run).unwrap();
        assert_eq!(watch.waiting(&run.session_file), 0);
        assert!(!watch.is_dispatch());
        // A session that isn't a dispatch.
        assert_eq!(MailWatch::default().waiting(&sessions.join("other.jsonl")), 0);
    }

    /// The first id an agent reports for itself is kept with its run, only from a hook showing
    /// its launch's token; later ones aren't.
    #[test]
    fn the_first_conversation_its_own_agent_reports_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("company/projects/p/sessions");
        std::fs::create_dir_all(sessions.join("runs")).unwrap();
        let run = saved(&sessions, 1, None, false);
        let token = new_hook_token().unwrap();
        set_launch(&run.session_file, &sessions, &token).unwrap();
        // Without its launch's token, or with another's: nothing is kept.
        assert!(set_reported_conversation(&run.session_file, "forged", None).is_err());
        assert!(set_reported_conversation(&run.session_file, "forged", Some(&new_hook_token().unwrap())).is_err());
        assert_eq!(read(&run.file).unwrap().reported_conversation, None);
        set_reported_conversation(&run.session_file, "first", Some(&token)).unwrap();
        set_reported_conversation(&run.session_file, "second", Some(&token)).unwrap();
        assert_eq!(read(&run.file).unwrap().reported_conversation.as_deref(), Some("first"));
        assert!(!read(&run.file).unwrap().hook_token.unwrap().contains(&token), "only its hash is kept");
    }
}
