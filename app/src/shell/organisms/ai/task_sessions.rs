//! A task's sessions: the agent conversations opened to do it, its own and its sub-tasks'. The
//! panel lists them; picking one shows THAT session's conversation under the same brief (the
//! brief stays on top, only the chat part switches), with a line naming it and the way back to
//! the assignee's chat. With three or more, a switcher above the chat mirrors the panel's rows.
//! A finished session's composer resumes the same conversation with its agent's resume flag;
//! it never starts a fresh run. Each session keeps its own scroll position and draft.

use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, FontWeight, SharedString, Window, div, prelude::*, px};

use loomfox_core::task::TaskStatus;
use loomfox_core::task_state::TaskState;
use loomfox_core::usage::{Run, Session};

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::atoms::logos::agent_glyph;
use crate::shell::molecules::foxes::fox_avatar;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::task_page::TaskPageData;
use crate::tokens::icons::{CHEVRON_LEFT, icon};
use crate::tokens::theme::Theme;
use crate::ui::input::TextInput;

/// Which session: the task its runs ran (project and key), its bot, and its agent's conversation
/// (else its one session file's id, for an agent that keeps none). A resumed conversation is one
/// session however many runs it took.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) struct SessionKey {
    pub project: String,
    pub task: String,
    pub fox: String,
    pub conversation: Option<String>,
    pub id: String,
}

impl SessionKey {
    /// Whether run `session` is one of this session's.
    pub fn has(&self, session: &Session) -> bool {
        session.project == self.project
            && session.task.as_deref() == Some(self.task.as_str())
            && session.fox.as_deref() == Some(self.fox.as_str())
            && match &self.conversation {
                Some(conversation) => session.conversation.as_ref() == Some(conversation),
                None => session.id == self.id,
            }
    }

    /// Its name for the drafts and scroll positions kept per session.
    pub fn slot(&self) -> String {
        format!("{}/{}/{}/{}", self.project, self.task, self.fox, self.conversation.as_deref().unwrap_or(&self.id))
    }
}

/// One session in the list.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct TaskSession {
    /// None: the assignee's main session (every run of theirs on the task itself), whose
    /// conversation is the task's own chat.
    pub key: Option<SessionKey>,
    /// Its number on the task, by when it began: "session 2".
    pub n: usize,
    pub fox: String,
    pub agent: String,
    /// The task its runs ran: the page's own, or a sub-task's.
    pub task: String,
    /// Its newest run's session, for how it ended and its conversation.
    pub last: Session,
    /// Every session file it ran in.
    pub files: Vec<PathBuf>,
    pub started: u64,
}

impl TaskSession {
    pub fn main(&self) -> bool {
        self.key.is_none()
    }
}

/// The sessions of a task whose own runs are `runs` and whose sub-tasks' runs are `child_runs`:
/// the assignee `assignee`'s on the task itself as one (the main one, always first), then every
/// other bot's or sub-task's conversation, each numbered by when it began.
pub(in crate::shell) fn session_list(project: &str, task_key: &str, assignee: Option<&str>, runs: &[Run], child_runs: &[Run]) -> Vec<TaskSession> {
    let mut out: Vec<TaskSession> = Vec::new();
    for run in runs.iter().chain(child_runs) {
        let session = &run.session;
        let Some(fox) = session.fox.clone() else { continue };
        let Some(task) = session.task.clone() else { continue };
        let main = task == task_key && session.project == project && assignee == Some(fox.as_str());
        let key = (!main).then(|| SessionKey {
            project: session.project.clone(),
            task: task.clone(),
            fox: fox.clone(),
            conversation: session.conversation.clone(),
            id: session.id.clone(),
        });
        match out.iter_mut().find(|known| match (&known.key, &key) {
            (None, None) => true,
            (Some(known), Some(_)) => known.has(session),
            _ => false,
        }) {
            Some(known) => {
                known.files.push(session.file.clone());
                known.started = known.started.min(session.started);
                if session.started >= known.last.started {
                    known.last = session.clone();
                    known.agent = session.agent.clone();
                }
            },
            None => out.push(TaskSession {
                key,
                n: 0,
                fox,
                agent: session.agent.clone(),
                task,
                last: session.clone(),
                files: vec![session.file.clone()],
                started: session.started,
            }),
        }
    }
    out.sort_by_key(|session| session.started);
    for (ix, session) in out.iter_mut().enumerate() {
        session.n = ix + 1;
    }
    // The assignee's main session first; the rest by when they began.
    out.sort_by_key(|session| (!session.main(), session.started));
    out
}

/// "codex resume" or "claude --resume": how `command` (an agent's program) resumes a
/// conversation, None when it can't.
pub(in crate::shell) fn resume_words(command: &str, resume: loomfox_core::agents::Resume) -> Option<String> {
    let program = std::path::Path::new(command).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| command.to_string());
    match resume {
        loomfox_core::agents::Resume::Flag(word) | loomfox_core::agents::Resume::Subcommand(word) => Some(format!("{program} {word}")),
        loomfox_core::agents::Resume::None => None,
    }
}

/// The session line's words after the agent: "session 2", then where it stands, then what it
/// was for ("for sub-task OPN-9", or "main chat" for the assignee's).
pub(in crate::shell) fn session_for(session: &TaskSession, sub_id: Option<&str>) -> String {
    match (session.main(), sub_id) {
        (true, _) => "main chat".into(),
        (false, Some(id)) => format!("for sub-task {id}"),
        (false, None) => "on this task".into(),
    }
}

impl Shell {
    /// The page's sessions, as the panel and the switcher list them.
    pub(in crate::shell) fn task_session_list(&self, data: &TaskPageData) -> Vec<TaskSession> {
        session_list(&data.project_id, &data.task.key, data.task.fox.as_deref(), &data.runs, &data.child_runs)
    }

    /// Where session `session` stands now: its open terminal's state while it has one, else
    /// how its newest run ended.
    pub(in crate::shell) fn session_glyph(&self, company: &CompanyView, session: &TaskSession, now: u64) -> (Glyph, String, Option<TaskState>) {
        let open = company.home.sessions.iter().filter(|open| session.files.contains(&open.session.file)).max_by_key(|open| open.session.started);
        match open {
            Some(open) => {
                let mut glyph = Glyph::of(&open.state);
                // A sub-task's session at its prompt once that sub-task is done handed it in: Done.
                let page_task = self.tp.data.as_ref().map(|data| data.task.key.clone()).unwrap_or_default();
                if matches!(glyph, Glyph::Idle | Glyph::Stopped) && session.task != page_task && self.sub_task_status(company, &session.task) == Some(TaskStatus::Done) {
                    glyph = Glyph::Done;
                }
                let word = match glyph {
                    Glyph::Working => format!("{} {}", glyph.label(), short_elapsed(now.saturating_sub(open.session.turn_started.unwrap_or(open.session.started)))),
                    Glyph::Idle if open.session.last > 0 => format!("{} {}", glyph.label(), short_elapsed(now.saturating_sub(open.session.last))),
                    _ => glyph.label().to_string(),
                };
                (glyph, word, Some(open.state.clone()))
            },
            None => {
                let (glyph, word) = crate::shell::molecules::task_state::run_outcome(&session.last);
                (glyph, word, None)
            },
        }
    }

    /// Whether session `session` is the one shown in the chat part.
    pub(in crate::shell) fn session_shown(&self, session: &TaskSession) -> bool {
        self.tp.session == session.key
    }

    /// The panel's Sessions: one row per session (face, name, the agent's mark with its name as
    /// the tooltip, where it stands). A row opens that session's conversation under the brief;
    /// the open one shows selected.
    pub(in crate::shell) fn task_sessions(&self, company: &CompanyView, data: &TaskPageData, now: u64, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.task_session_list(data);
        if list.is_empty() {
            return None;
        }
        let many = list.len() >= SWITCHER_FROM;
        let rows = list.into_iter().enumerate().map(|(ix, session)| {
            let profile = company.profile(&session.fox);
            let name = profile.map(|fox| fox.name.clone()).unwrap_or_else(|| session.fox.clone());
            let (glyph, word, _) = self.session_glyph(company, &session, now);
            // The main session shows selected only with the switcher; with two, nothing is
            // selected until another session is open.
            let selected = self.session_shown(&session) && (many || !session.main());
            let agent_name = self.agent_label(&session.agent);
            let mark = crate::ui::tooltip::Tooltip::new(SharedString::from(format!("tp-session-agent-{ix}")), agent_name.clone())
                .trigger(div().id(("tp-session-agent", ix)).flex_none().child(agent_glyph(&session.agent, &agent_name, 14.0)));
            let key = session.key.clone();
            probed(
                format!("tp-session-{ix}"),
                div()
                    .id(("tp-session", ix))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(9.0))
                    .pr(px(8.0))
                    .py(px(9.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(if selected { gpui::rgb(0x45454A) } else { gpui::rgb(0x232326) })
                    .when(selected, |this| this.bg(gpui::rgb(0x18181B)).shadow(vec![ring(0x45454A)]))
                    .text_size(px(13.0))
                    .cursor_pointer()
                    .when(!selected, |this| this.hover(|this| this.bg(gpui::rgb(0x141416))))
                    .child(fox_avatar(&name, profile.and_then(|fox| fox.portrait.as_ref()), 18.0))
                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(name))
                    .child(mark)
                    .child(div().flex_1())
                    .child(div().flex_none().pl(px(4.0)).text_size(px(12.0)).font_weight(FontWeight::MEDIUM).child(crate::shell::molecules::task_state::glyph_word(
                        glyph,
                        word,
                        format!("tp-session-{ix}"),
                        theme,
                        cx,
                    )))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_session(key.clone(), window, cx))),
            )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(t!("task.sessions").to_string()))
                .children(rows)
                .into_any_element(),
        )
    }

    /// Shows session `key`'s conversation in the chat part (None: the assignee's chat). The
    /// composer's draft and files and the scroll position stay with the session they belong to.
    pub(in crate::shell) fn open_task_session(&mut self, key: Option<SessionKey>, window: &mut Window, cx: &mut Context<Self>) {
        if self.tp.session == key {
            return;
        }
        let slot = |key: &Option<SessionKey>| key.as_ref().map(SessionKey::slot).unwrap_or_default();
        let (from, to) = (slot(&self.tp.session), slot(&key));
        let (input, files) = self.tp.drafts.remove(&to).unwrap_or_else(|| (new_reply_box(cx), Vec::new()));
        let old_input = std::mem::replace(&mut self.tp.reply, input);
        let old_files = std::mem::replace(&mut self.tp.files, files);
        self.tp.drafts.insert(from, (old_input, old_files));
        self.tp.session = key;
        self.tp.session_data = None;
        self.tp.session_ran = None;
        self.tp.reply_to = None;
        self.tp.sent = None;
        self.tp.notice = None;
        self.load_session_data(cx);
        self.set_reply_placeholder(cx);
        let _ = window;
        cx.notify();
    }

    /// Reads the open session's task, chat and runs off the UI thread (a sub-task's session
    /// lives in the sub-task's chat).
    pub(in crate::shell) fn load_session_data(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.tp.session.clone() else { return };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == key.project) else { return };
        let (project_path, company_path, foxes) = (project.path.clone(), company.path.clone(), company.foxes.clone());
        let read_key = key.clone();
        let job = cx.background_executor().spawn(async move {
            let project = loomfox_core::Project::open(project_path);
            let task = loomfox_core::task::get(&project, &foxes, &read_key.task).ok()?;
            let runs: Vec<Run> = loomfox_core::usage::task_runs(&company_path, &read_key.project, &read_key.task)
                .into_iter()
                .filter(|run| read_key.has(&run.session))
                .collect();
            let started = runs.iter().map(|run| run.session.started).min().unwrap_or(0);
            // Its bot's messages, and yours from when the session began: another bot's lines on
            // the same task belong to their own session.
            let chat = loomfox_core::task::chat(&project, &task)
                .into_iter()
                .filter(|message| {
                    message.by == read_key.fox
                        || (message.by == loomfox_core::fox::GOD && loomfox_core::time::parse_rfc3339(&message.ts).is_some_and(|at| at >= started))
                })
                .collect();
            let id = task.id.clone().unwrap_or_else(|| task.key.clone());
            let mut events: Vec<loomfox_core::activity::Event> =
                loomfox_core::activity::recent(&company_path, usize::MAX).into_iter().filter(|event| event.task.as_deref() == Some(id.as_str())).collect();
            events.reverse();
            // The model its newest run went on with: the default a resume offers.
            let ran = runs
                .iter()
                .max_by_key(|run| run.session.started)
                .and_then(|run| crate::shell::organisms::run_trace::trace_of_session(&run.session, false).model);
            Some((TaskPageData::of_session(read_key.project.clone(), task, chat, runs, events, company_path), ran))
        });
        cx.spawn(async move |this, cx| {
            let read = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.tp.session.as_ref() == Some(&key) {
                    let (data, ran) = read.unzip();
                    this.tp.session_data = data;
                    this.tp.session_ran = ran.flatten();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The line naming the open session: "Theo · [mark] Codex · session 2 · Done · for sub-task
    /// OPN-9", with "Back to Nadia's chat" on its right while there is no switcher.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn session_line(&self, company: &CompanyView, data: &TaskPageData, session: &TaskSession, list_len: usize, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let profile = company.profile(&session.fox);
        let name = profile.map(|fox| fox.name.clone()).unwrap_or_else(|| session.fox.clone());
        let agent_name = self.agent_label(&session.agent);
        let (glyph, word, _) = self.session_glyph(company, session, now);
        let sub_id = (!session.main()).then(|| self.sub_task_id(company, &session.task)).flatten();
        let sep = || div().flex_none().text_color(gpui::rgb(0x6F6E72)).child("·");
        let back = (list_len < SWITCHER_FROM && !session.main()).then(|| {
            let assignee = data.task.fox.as_deref().map(|fox| company.profile(fox).map(|fox| fox.name.clone()).unwrap_or_else(|| fox.to_string()));
            let label = match assignee {
                Some(name) => format!("Back to {name}’s chat"),
                None => "Back to the task’s chat".into(),
            };
            div().ml_auto().flex_none().child(probed(
                "tp-session-back",
                div()
                    .id("tp-session-back")
                    .flex_none()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(gpui::rgb(0xF6F5F4))
                    .cursor_pointer()
                    .hover(|this| this.bg(gpui::rgb(0x1E1E21)))
                    .child(icon(CHEVRON_LEFT).size(px(13.0)).text_color(gpui::rgb(0xAAA9AD)))
                    .child(label)
                    .on_click(cx.listener(|this, _, window, cx| this.open_task_session(None, window, cx))),
            ))
        });
        probed(
            "tp-session-line",
            div()
                .w_full()
                .min_w_0()
                .flex()
                // A narrow column wraps it rather than cut it off.
                .flex_wrap()
                .items_center()
                .gap_x(px(8.0))
                .gap_y(px(4.0))
                .text_size(px(13.0))
                .text_color(gpui::rgb(0x8E8D91))
                .whitespace_nowrap()
                .child(fox_avatar(&name, profile.and_then(|fox| fox.portrait.as_ref()), 20.0))
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_size(px(14.0)).text_color(gpui::rgb(0xF6F5F4)).child(name))
                .child(sep())
                .child(div().flex_none().flex().items_center().gap(px(5.0)).child(agent_glyph(&session.agent, &agent_name, 14.0)).child(agent_name))
                .child(sep())
                .child(div().flex_none().child(format!("session {}", session.n)))
                .child(sep())
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(crate::shell::molecules::task_state::glyph_word(glyph, word, "tp-session-line", theme, cx)))
                .child(sep())
                .child(div().min_w_0().truncate().child(session_for(session, sub_id.as_deref())))
                .children(back)
                .into_any_element(),
        )
    }

    /// The switcher above the chat, with three or more sessions: a segment per session (face,
    /// name, agent, where it stands), the open one filled. A segment does what its panel row does.
    pub(in crate::shell) fn session_switcher(&self, company: &CompanyView, list: &[TaskSession], now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let segments = list.iter().enumerate().map(|(ix, session)| {
            let profile = company.profile(&session.fox);
            let name = profile.map(|fox| fox.name.clone()).unwrap_or_else(|| session.fox.clone());
            let agent_name = self.agent_label(&session.agent);
            let (glyph, _, _) = self.session_glyph(company, session, now);
            let on = self.session_shown(session);
            let key = session.key.clone();
            probed(
                format!("tp-switch-{ix}"),
                div()
                    .id(("tp-switch", ix))
                    .flex_none()
                    .h(px(30.0))
                    .pl(px(6.0))
                    .pr(px(12.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if on { gpui::rgb(0xF6F5F4) } else { gpui::rgb(0xAAA9AD) })
                    .when(on, |this| this.bg(gpui::rgb(0x232326)).shadow(vec![gpui::BoxShadow {
                        color: gpui::rgba(0x00000066).into(),
                        offset: gpui::point(px(0.0), px(1.0)),
                        blur_radius: px(2.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }]))
                    .cursor_pointer()
                    .when(!on, |this| this.hover(|this| this.text_color(gpui::rgb(0xF6F5F4))))
                    .child(fox_avatar(&name, profile.and_then(|fox| fox.portrait.as_ref()), 20.0))
                    .child(name)
                    .child(agent_glyph(&session.agent, &agent_name, 13.0))
                    .child(div().font_weight(FontWeight::NORMAL).text_color(gpui::rgb(0x8E8D91)).child(agent_name))
                    .child(crate::shell::glyph_mark(glyph, 12.0, format!("tp-switch-mark-{ix}"), theme, cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_session(key.clone(), window, cx))),
            )
        });
        probed(
            "tp-switcher",
            div()
                .max_w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .p(px(4.0))
                .rounded(px(19.0))
                .border_1()
                .border_color(gpui::rgb(0x232326))
                .bg(gpui::rgb(0x0F0F11))
                .children(segments)
                .into_any_element(),
        )
    }

    /// The short id of sub-task `key` of the page's project, when it has one.
    fn sub_task_status(&self, company: &CompanyView, key: &str) -> Option<TaskStatus> {
        let project = self.tp.data.as_ref().map(|data| data.project_id.clone())?;
        company
            .task_rows()
            .filter_map(|row| Some((company.projects.get(row.project)?.id.clone(), row.task.as_ref()?)))
            .find(|(id, task)| *id == project && task.key == key)
            .map(|(_, task)| task.status)
    }

    fn sub_task_id(&self, company: &CompanyView, key: &str) -> Option<String> {
        let project = self.tp.data.as_ref().map(|data| data.project_id.clone())?;
        company
            .task_rows()
            .filter_map(|row| Some((company.projects.get(row.project)?.id.clone(), row.task.as_ref()?)))
            .find(|(id, task)| *id == project && task.key == key)
            .and_then(|(_, task)| task.id.clone())
    }

    /// The row that ends a finished session's conversation: "Session ended · Done · 19:53",
    /// and "OPN-9 marked done" when its task is.
    pub(in crate::shell) fn session_end_row(&self, data: &TaskPageData, session: &TaskSession, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let last = &session.last;
        if !last.exited {
            return None;
        }
        let (glyph, word) = crate::shell::molecules::task_state::run_outcome(last);
        let now = loomfox_core::time::now_secs();
        let mut words = format!("Session ended · {word} · {}", crate::shell::pages::approval_detail::clock(last.last, now));
        if data.task.status == loomfox_core::task::TaskStatus::Done {
            let id = data.task.id.clone().unwrap_or_else(|| data.task.key.clone());
            words.push_str(&format!(" · {id} marked done"));
        }
        Some(probed(
            "tp-session-ended",
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.5))
                .text_color(gpui::rgb(0x8E8D91))
                .child(crate::shell::glyph_mark(glyph, 12.0, "tp-session-ended-mark", theme, cx))
                .child(words)
                .into_any_element(),
        ))
    }

    /// The session's composer line and whether sending can resume it: "Theo answers · resumes
    /// session 2 with codex resume"; a live one just answers; an agent that can't resume says so.
    pub(in crate::shell) fn session_reach(&self, company: &CompanyView, session: &TaskSession) -> (String, bool) {
        let name = company.profile(&session.fox).map(|fox| fox.name.clone()).unwrap_or_else(|| session.fox.clone());
        let live = company.home.runs.iter().any(|run| run.reachable && session.files.contains(&run.file));
        if live {
            return (format!("{name} answers"), true);
        }
        let spec = self.agents.specs.iter().find(|spec| spec.id == session.agent);
        let words = spec.and_then(|spec| resume_words(&spec.command, spec.caps.resume));
        let conversation = session.last.conversation.as_deref().is_some_and(loomfox_core::agents::valid_conversation_id);
        match words {
            Some(words) if conversation => (format!("{name} answers · resumes session {} with {words}", session.n), true),
            _ => (format!("This session can’t be resumed: {} keeps no conversation to go on with", self.agent_label(&session.agent)), false),
        }
    }

    /// Send in a session's composer: the message goes in its task's chat and to that session,
    /// typed in while it runs, else to a run that resumes its conversation. Never a fresh run.
    pub(in crate::shell) fn send_session_reply(&mut self, session: &TaskSession, cx: &mut Context<Self>) {
        let Some(key) = session.key.clone() else { return };
        let typed = self.tp.reply.read(cx).text().trim().to_string();
        if typed.is_empty() && self.tp.files.is_empty() {
            return;
        }
        let Some(company) = self.current_company() else { return };
        if !self.session_reach(company, session).1 {
            return;
        }
        let Some(project) = company.projects.iter().find(|project| project.id == key.project) else { return };
        let (project_path, company_path, foxes) = (project.path.clone(), company.path.clone(), company.foxes.clone());
        let held = self.tp.files.clone();
        let pick = loomfox_core::decided::SessionPick { fox: key.fox.clone(), conversation: session.last.conversation.clone(), files: session.files.clone() };
        // It resumes on the session's own agent, with the model it ran with unless another was
        // picked in this box.
        let mut model_pick = self.tp.session_picks.get(&key.slot()).cloned().unwrap_or_default();
        if model_pick.model.is_none() {
            model_pick.model = self.tp.session_ran.clone();
        }
        let agent = self.agents.spec(&session.agent).cloned();
        // The box is free at once; the message is written, and the session reached, off the UI
        // thread.
        self.tp.reply.update(cx, |input, cx| input.prefill("", cx));
        self.tp.files.clear();
        self.co.error = None;
        cx.notify();
        let (files, said) = (held.clone(), typed.clone());
        let job = cx.background_spawn(async move {
            let project = loomfox_core::Project::open(project_path);
            let task = loomfox_core::task::get(&project, &foxes, &key.task)?;
            let (text, paths) = crate::shell::pages::task_page::save_attachments(&project, &task, &typed, &files)?;
            let company = loomfox_core::Company::open(&company_path).ok_or_else(|| "The company is gone.".to_string())?;
            let reach = loomfox_core::decided::session_message(&company, &project, &task, &pick, &text, &paths, &crate::shell::live_session_files())?;
            Ok::<_, String>((company, reach))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((company, reach)) => {
                        if reach.fox.is_some() {
                            this.reach_bot_on(company, reach, agent, model_pick, cx, |_, _, _| {});
                        }
                    },
                    Err(error) => {
                        // Not sent: back in the box, to send again.
                        if this.tp.reply.read(cx).text().is_empty() {
                            this.tp.reply.update(cx, |input, cx| input.prefill(&said, cx));
                            if this.tp.files.is_empty() {
                                this.tp.files = held;
                            }
                        }
                        this.co.error = Some(error);
                    },
                }
                this.reload(cx);
                this.load_task_page(cx);
                this.load_session_data(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

/// From this many sessions on, the switcher sits above the chat.
/// "6m", "1h 4m", "40s": a session row's time, whole minutes once past one.
pub(in crate::shell) fn short_elapsed(secs: u64) -> String {
    if secs < 60 { super::model::elapsed(secs) } else { super::model::elapsed(secs - secs % 60) }
}

pub(in crate::shell) const SWITCHER_FROM: usize = 3;

/// A selected row's 1px inner ring.
fn ring(hex: u32) -> gpui::BoxShadow {
    gpui::BoxShadow { color: gpui::rgb(hex).into(), offset: gpui::point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(1.0), inset: true }
}

/// A fresh, empty composer box for a session's draft.
pub(in crate::shell) fn new_reply_box(cx: &mut gpui::App) -> Entity<TextInput> {
    cx.new(|cx| crate::ui::textarea::Textarea::new(cx).bare())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, fox: &str, task: &str, conversation: Option<&str>, started: u64) -> Run {
        Run {
            session: Session {
                id: id.into(),
                file: PathBuf::from(format!("/s/{id}.jsonl")),
                project: "forge".into(),
                fox: Some(fox.into()),
                worktree: None,
                agent: if fox == "theo" { "codex".into() } else { "claude".into() },
                task: Some(task.into()),
                started,
                last: started + 60,
                exited: true,
                exit_code: Some(0),
                exit_how: None,
                closed: false,
                status: None,
                detail: None,
                turn_started: None,
                turn_ended: None,
                transcripts: Vec::new(),
                conversation: conversation.map(str::to_string),
                trust_stop: None,
            },
            usd: None,
            input: None,
            output: None,
            cached: None,
        }
    }

    #[test]
    fn the_assignees_runs_are_one_main_session_first_and_a_resumed_conversation_is_one() {
        let runs = vec![run("a", "nadia", "2", Some("c1"), 100), run("b", "nadia", "2", Some("c9"), 300), run("r", "reed", "2", None, 250)];
        let child = vec![run("t1", "theo", "9", Some("th"), 200), run("t2", "theo", "9", Some("th"), 400)];
        let list = session_list("forge", "2", Some("nadia"), &runs, &child);
        assert_eq!(list.len(), 3);
        assert!(list[0].main() && list[0].fox == "nadia" && list[0].n == 1, "{list:?}");
        assert_eq!(list[0].files.len(), 2, "every run of the assignee's on the task");
        assert_eq!((list[1].fox.as_str(), list[1].n, list[1].task.as_str()), ("theo", 2, "9"));
        assert_eq!(list[1].files.len(), 2, "a resumed conversation is one session");
        assert_eq!(list[1].last.id, "t2", "its newest run");
        assert_eq!((list[2].fox.as_str(), list[2].n), ("reed", 3));
    }

    #[test]
    fn a_session_key_matches_its_conversation_or_its_one_file() {
        let theo = &run("t1", "theo", "9", Some("th"), 200).session;
        let key = SessionKey { project: "forge".into(), task: "9".into(), fox: "theo".into(), conversation: Some("th".into()), id: "t1".into() };
        assert!(key.has(theo));
        assert!(key.has(&run("t2", "theo", "9", Some("th"), 400).session), "a later run of the same conversation");
        assert!(!key.has(&run("t3", "theo", "9", Some("other"), 400).session));
        let plain = SessionKey { conversation: None, ..key };
        assert!(plain.has(theo) && !plain.has(&run("t2", "theo", "9", Some("th"), 400).session));
    }

    #[test]
    fn resume_words_name_the_agents_own_flag() {
        use loomfox_core::agents::Resume;
        assert_eq!(resume_words("codex", Resume::Subcommand("resume")).as_deref(), Some("codex resume"));
        assert_eq!(resume_words("/usr/local/bin/claude", Resume::Flag("--resume")).as_deref(), Some("claude --resume"));
        assert_eq!(resume_words("aider", Resume::None), None);
    }
}
