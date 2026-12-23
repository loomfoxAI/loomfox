//! What the phone is shown: plain data. Each list item carries what its answer needs (a
//! command's hash). The only path of the Mac it names is the folder a command runs in, which
//! you need to judge it.

use std::path::Path;

use loomfox_core::approval::{Approval, Status};
use loomfox_core::channel::Post;
use loomfox_core::fox::GOD;
use loomfox_core::mail::Mail;
use loomfox_core::needs::Waiting;
use loomfox_core::workflow_chat::Turn;
use loomfox_core::{Company, Project};
use loomfox_host::decided::Reached;

pub use loomfox_link::view::*;

/// `approved`, `declined`, …
pub fn status_word(status: Status) -> &'static str {
    match status {
        Status::Approved => "approved",
        Status::Declined => "declined",
        Status::ChangesRequested => "changes_requested",
        Status::Snoozed => "snoozed",
        _ => "pending",
    }
}

/// How mail of yours reached a bot, in words.
pub fn reached_line(reached: &Reached) -> String {
    match reached {
        Reached::Typed | Reached::Woken(_) => "Sent. The bot was woken to read it.".into(),
        Reached::Asks => "Sent. The bot is asking you something: it reads this after your answer.".into(),
        Reached::AtTurnEnd => "Sent. The bot reads it when its turn ends.".into(),
        Reached::AfterDraft => "Sent. The bot reads it once what is typed in its session on your computer is sent or cleared.".into(),
        Reached::Waits(why) => format!("Sent. The bot reads it at its next run ({why})."),
    }
}

/// The names of bots `ids` of `company`.
pub fn names(company: &Company, ids: &[String]) -> Vec<String> {
    let foxes = company.foxes();
    ids.iter().map(|id| foxes.iter().find(|fox| fox.id == *id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone())).collect()
}

/// What waits in one company, as the phone lists it.
pub fn needs_of(root: &Path, waiting: &Waiting, _now: u64) -> Vec<NeedView> {
    let key = loomfox_core::needs::key_of(root, &waiting.company).unwrap_or_default();
    let company = Company::open(&waiting.company);
    let name_of = |id: &str| match &company {
        Some(company) => names(company, &[id.to_string()]).remove(0),
        None => id.to_string(),
    };
    let mut out: Vec<NeedView> = waiting.approvals.iter().map(|item| approval_view(&key, &waiting.name, company.as_ref(), &waiting.company, item, &name_of)).collect();
    out.extend(waiting.mail.iter().map(|mail| mail_view(&key, &waiting.name, company.as_ref(), mail)));
    // A budget at its stop and clashing memory are settled on the Mac.
    for fox in &waiting.budgets {
        out.push(NeedView::OnMac {
            company: key.clone(),
            company_name: waiting.name.clone(),
            n: 0,
            what: "budget".into(),
            title: format!("{} is at the budget limit", fox.name),
            from: fox.name.clone(),
            from_id: fox.id.clone(),
            asked: String::new(),
        });
    }
    for run in &waiting.clashes {
        let id = run.worker.clone().unwrap_or_default();
        let who = run.worker.as_deref().map(&name_of).unwrap_or_default();
        out.push(NeedView::OnMac {
            company: key.clone(),
            company_name: waiting.name.clone(),
            n: run.n,
            what: "memory".into(),
            title: format!("{who}'s memory changes clash with another run's"),
            from: who,
            from_id: id,
            asked: String::new(),
        });
    }
    out
}

fn approval_view(key: &str, company_name: &str, open: Option<&Company>, company: &Path, item: &Approval, name_of: &dyn Fn(&str) -> String) -> NeedView {
    let (key, company_name) = (key.to_string(), company_name.to_string());
    // A command request, told apart by Loomfox's own record too: shown as recorded
    // ([`loomfox_core::needs::shown_approvals`]), whatever the item's fields now say.
    if loomfox_host::actions::is_command(company, item) {
        let ask = item.access.clone().unwrap_or_default();
        let task_id = ask.task.clone().or_else(|| item.task.clone());
        let task = task_id.as_deref().and_then(|id| open.and_then(|open| find_task(open, id))).map(|(_, task)| TaskRef { id: task.id.clone().unwrap_or(task.key.clone()), title: task.title });
        let steps = match (open, &task) {
            (Some(open), Some(task)) => task_steps(open, &task.id, 3),
            _ => Vec::new(),
        };
        let bot = name_of(&ask.fox);
        let why = [ask.why.trim(), item.summary.trim()].into_iter().find(|why| !why.is_empty()).map(str::to_string).unwrap_or_else(|| {
            // A command request is filed when the agent's own permission settings stop it.
            let agent = if ask.agent.is_empty() { "agent".to_string() } else { ask.agent.clone() };
            format!("{bot}’s {agent} settings ask before this command, so the turn stops here.")
        });
        return NeedView::Command {
            company: key,
            company_name,
            n: item.n,
            bot,
            bot_id: ask.fox.clone(),
            agent: ask.agent,
            title: item.title.clone(),
            call: ask.target,
            tool: ask.tool,
            place: ask.place,
            cwd: ask.cwd,
            cwd_usual: ask.cwd_usual,
            extra: ask.extra,
            hash: ask.hash,
            asked: item.created.clone(),
            expires: ask.expires.unwrap_or_default(),
            why,
            task,
            steps,
        };
    }
    if loomfox_host::actions::is_folder_ask(company, item)
        && let Some(ask) = &item.access
    {
        let folder = Path::new(&ask.target).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let project = ask
            .project
            .as_deref()
            .and_then(|id| open.and_then(|open| open.projects().into_iter().find(|project| project.id == id)))
            .map(|project| project.name)
            .unwrap_or_default();
        return NeedView::Folder {
            company: key,
            company_name,
            n: item.n,
            bots: ask.waiters().iter().map(|waiter| name_of(&waiter.fox)).collect(),
            bot_ids: ask.waiters().iter().map(|waiter| waiter.fox.clone()).collect(),
            agent: ask.agent.clone(),
            title: item.title.clone(),
            place: ask.place.clone(),
            folder,
            why: ask.why.clone(),
            asked: item.created.clone(),
            project,
            task: ask.task.clone().or_else(|| item.task.clone()),
        };
    }
    on_mac(&key, &company_name, item, name_of)
}

fn on_mac(company: &str, company_name: &str, item: &Approval, name_of: &dyn Fn(&str) -> String) -> NeedView {
    NeedView::OnMac {
        company: company.to_string(),
        company_name: company_name.to_string(),
        n: item.n,
        what: if item.can_retry() { "unfinished".into() } else { item.kind.as_str().to_string() },
        title: item.title.clone(),
        from: name_of(&item.requested_by),
        from_id: item.requested_by.clone(),
        asked: item.created.clone(),
    }
}

fn mail_view(key: &str, company_name: &str, open: Option<&Company>, mail: &Mail) -> NeedView {
    // A run's mail names the bot it runs as, and a channel question carries its answers.
    let (from_id, agent) = match open {
        Some(open) => sender(open, &mail.from),
        None => (String::new(), String::new()),
    };
    let asked = open.and_then(|open| asking_post(open, mail));
    let body = asked.as_ref().map(|post| post.text.clone()).unwrap_or_else(|| mail.body.clone());
    let channel = asked.as_ref().and_then(|_| mail.subject.strip_prefix('#')).map(str::to_string);
    let thread = asked.as_ref().map(|post| post.thread.clone().unwrap_or_else(|| post.id.clone()));
    let choices = asked.map(|post| post.choices).unwrap_or_default();
    NeedView::Message {
        company: key.to_string(),
        company_name: company_name.to_string(),
        id: mail.id.clone(),
        from: mail.from_name.clone(),
        from_id,
        kind: mail.kind.as_str().to_string(),
        subject: mail.subject.clone(),
        body,
        task: mail.task.clone(),
        at: mail.at.clone(),
        agent,
        choices,
        channel,
        thread,
    }
}

/// The bot (id) a mail handle names (`worker:mira`, or `dispatch:3`, the run of a bot), and its
/// agent as people know it.
fn sender(company: &Company, handle: &str) -> (String, String) {
    let id = if let Some(n) = handle.strip_prefix("dispatch:").and_then(|n| n.parse().ok()) {
        loomfox_core::dispatch::get(company, n).and_then(|run| run.worker).unwrap_or_default()
    } else {
        handle.strip_prefix("worker:").unwrap_or(handle).to_string()
    };
    let agent = company.foxes().into_iter().find(|fox| fox.id == id).map(|fox| agent_name(&fox.agent)).unwrap_or_default();
    (id, agent)
}

/// The channel post that left `mail` (a bot calling you in a channel): its own words are what
/// the phone shows, not the mail's directions for agents, and its choices are the answers.
fn asking_post(company: &Company, mail: &Mail) -> Option<Post> {
    let name = mail.subject.strip_prefix('#')?;
    let channel = loomfox_core::channel::get(&company.path, name)?;
    let waiting = [mail.clone()];
    loomfox_core::channel::posts(&channel).into_iter().rev().find(|post| loomfox_core::channel::asked_mail(&waiting, &channel, post).is_some())
}

/// An agent id as people know it ("Claude Code"); empty for none.
pub fn agent_name(id: &str) -> String {
    if id.trim().is_empty() { String::new() } else { loomfox_agents::catalog::name_of(id) }
}

/// A post as the phone shows it.
pub fn post_view(post: Post) -> PostView {
    let by = if post.by == GOD { "you".to_string() } else { post.by };
    PostView { id: post.id, at: post.ts, by, by_name: post.by_name, text: post.text, thread: post.thread, called: Vec::new(), choices: post.choices }
}

/// A post as the phone shows it in `channel`, with who yours went to, by name: the bots it
/// @-mentioned, else every bot an untagged post goes to.
pub fn post_in(company: &Company, channel: &loomfox_core::channel::Channel, post: Post) -> PostView {
    let yours = post.by == GOD;
    let mentioned: Vec<String> = post.mentions.iter().filter(|id| *id != GOD && !id.starts_with('@')).cloned().collect();
    let called = if !yours {
        Vec::new()
    } else if !mentioned.is_empty() {
        names(company, &mentioned)
    } else if let Some(lead) = &post.lead {
        names(company, std::slice::from_ref(lead))
    } else if post.to_all || post.mentions.iter().any(|id| id == "@channel") {
        names(company, &loomfox_core::channel::everyone(company, channel))
    } else {
        Vec::new()
    };
    PostView { called, ..post_view(post) }
}

/// A channel as the phone lists it: who answers an untagged post, worked out here.
pub fn channel_view(company: &Company, channel: loomfox_core::channel::Channel) -> ChannelView {
    let posts = loomfox_core::channel::posts(&channel);
    let arrivals: Vec<u64> = posts
        .iter()
        .filter(|post| post.by != GOD && post.by != loomfox_core::channel::LOOMFOX)
        .filter_map(|post| loomfox_core::time::parse_rfc3339(&post.ts))
        .collect();
    let arrivals = arrivals[arrivals.len().saturating_sub(100)..].to_vec();
    let called_only = channel.unmentioned != loomfox_core::channel::Unmentioned::Everyone;
    let answer_ids = if called_only { Vec::new() } else { loomfox_core::channel::everyone(company, &channel) };
    let task = channel.task.as_deref().and_then(|id| find_task(company, id));
    let task_status = task.as_ref().map(|(_, task)| task.status.as_str().to_string()).unwrap_or_default();
    let done = task.as_ref().is_some_and(|(_, task)| task.status == loomfox_core::task::TaskStatus::Done);
    ChannelView {
        offer_archive: loomfox_core::channel::offer_archive(&channel, done),
        task: task.map(|(_, task)| TaskRef { id: task.id.clone().unwrap_or(task.key.clone()), title: task.title }).or_else(|| channel.task.clone().map(|id| TaskRef { id, title: String::new() })),
        task_status,
        members: names(company, &channel.members),
        answers: names(company, &answer_ids),
        answer_ids,
        called_only,
        count: posts.len(),
        last: posts.last().cloned().map(|post| post_in(company, &channel, post)),
        arrivals,
        archived: channel.archived.clone(),
        name: channel.name,
        purpose: channel.purpose,
    }
}

/// A DM turn as the phone shows it.
pub fn turn_view(company: &Company, turn: Turn) -> TurnView {
    let questions = turn.questions.clone();
    if turn.yours() {
        return TurnView { at: turn.ts, by: "you".into(), by_name: "You".into(), text: turn.text, questions };
    }
    let by_name = names(company, std::slice::from_ref(&turn.by)).remove(0);
    TurnView { at: turn.ts, by: turn.by, by_name, text: turn.text, questions }
}

/// A task as the phone shows it. `live` are the company's runs not ended; `waiting` the tasks
/// something waits on you for.
pub fn task_view(project: &Project, task: loomfox_core::task::Task, name: &dyn Fn(&str) -> String) -> TaskView {
    TaskView {
        project: project.name.clone(),
        id: task.id.unwrap_or(task.key),
        title: task.title,
        status: task.status.as_str().to_string(),
        bot: task.fox.as_deref().map(name),
        bot_id: task.fox.clone(),
        body: task.body,
        updated: task.updated,
        ..TaskView::default()
    }
}

/// Task `id` (its short id, or its key) of `company`, with its project.
pub fn find_task(company: &Company, id: &str) -> Option<(Project, loomfox_core::task::Task)> {
    let foxes = company.foxes();
    let ids: Vec<String> = foxes.iter().map(|fox| fox.id.clone()).collect();
    let name = |id: &str| foxes.iter().find(|fox| fox.id == id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
    company.projects().into_iter().filter(|project| !project.removed).find_map(|project| {
        let task = loomfox_core::task::list(&project, &ids, &name).into_iter().find(|task| task.id.as_deref() == Some(id) || task.key == id)?;
        Some((project, task))
    })
}

/// The newest `limit` steps of task `id`, in words, newest first: its activity lines, and the
/// approvals asked for it that you decided.
pub fn task_steps(company: &Company, id: &str, limit: usize) -> Vec<Step> {
    let who = |by: &str| if by == GOD || by.is_empty() { "You".to_string() } else { names(company, &[by.to_string()]).remove(0) };
    let mut steps: Vec<Step> = loomfox_core::activity::recent(&company.path, usize::MAX)
        .into_iter()
        .filter(|event| event.task.as_deref() == Some(id))
        .filter_map(|event| {
            let by = who(&event.by);
            let bot = event.fox.as_deref().map(&who).unwrap_or_else(|| by.clone());
            let detail = event.detail.clone().unwrap_or_default();
            let text = match event.verb.as_str() {
                "created" => format!("{by} made {id}"),
                "started" => format!("{bot} started on {id}"),
                "review" => format!("{bot} sent {id} for review"),
                "done" if event.by == GOD => format!("You approved {id}"),
                "done" => format!("{by} finished {id}"),
                "todo" => format!("{by} moved {id} back to To do"),
                "assigned" => format!("{id} went to {bot}"),
                "edited" => format!("{by} edited {id}"),
                "asked" if !detail.is_empty() => format!("{bot} asked: {detail}"),
                "asked" => format!("{bot} asked you something"),
                "stopped" => format!("{bot} stopped without reporting"),
                "interrupted" => format!("{bot}'s agent went away mid-work"),
                "failed" => format!("{bot}'s agent failed"),
                "discarded" => format!("{by} discarded {id}"),
                _ => return None,
            };
            Some(Step { text, at: event.ts })
        })
        .collect();
    for item in loomfox_core::approval::list(&company.path) {
        let about = item.access.as_ref().and_then(|ask| ask.task.clone()).or_else(|| item.task.clone());
        if about.as_deref() != Some(id) {
            continue;
        }
        let Some(at) = item.decided_at.clone() else { continue };
        let what = item.access.as_ref().map(|ask| ask.target.clone()).filter(|target| !target.is_empty()).unwrap_or_else(|| item.title.clone());
        let text = match item.status {
            Status::Approved => format!("You approved {what}"),
            Status::Declined => format!("You declined {what}"),
            _ => continue,
        };
        steps.push(Step { text, at });
    }
    steps.sort_by_key(|step| std::cmp::Reverse(loomfox_core::time::parse_rfc3339(&step.at).unwrap_or(0)));
    steps.truncate(limit);
    steps
}
