//! The task page's brief: what was asked and what came back, on top of one scroll with the
//! conversation after it. Title (the page's only large type), one meta line (status, who asked,
//! project, goal), the description as rendered markdown, the live line while its bot works, the
//! delivered result while it is in review or done (its summary, its pull request, branch and
//! files as rows, the checks it ran), then sub-tasks. A hairline and "Nadia picked up OPN-2"
//! start the chat. Once the title scrolls under the header, the header condenses to a strip
//! with the title and status; clicking the title scrolls back up. Everything shown is what the
//! task has: a row with nothing to say is left out.

use gpui::{AnimationExt, AnyElement, Context, FontWeight, ScrollHandle, SharedString, div, point, prelude::*, px};
use loomfox_core::activity::verb;
use loomfox_core::fox::GOD;
use loomfox_core::mail::Mail;
use loomfox_core::task::TaskStatus;
use loomfox_core::task_state::TaskState;

use crate::data::{CompanyView, RunView};
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::fox_avatar;
use crate::shell::molecules::task_state::state_badge;
use crate::shell::organisms::ai::task_sessions::SWITCHER_FROM;
use crate::shell::organisms::selectable_text;
use crate::shell::pages::approval_detail::clock;
use crate::shell::pages::onboarding::{probed, probed_shrink};
use crate::shell::pages::task_page::{TaskPageData, TaskScroll};
use crate::shell::templates::companies::quiet;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, EXTERNAL_LINK, FILE, FOLDER, GIT_BRANCH, GIT_PULL_REQUEST, ROTATE_CCW, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// The scroll's top padding above the title.
const BRIEF_TOP: f32 = 26.0;
/// How many changed files the delivered card lists before "+N more files".
const FILES_SHOWN: usize = 4;

/// The files the delivered card lists, and how many more it only counts: every file whose mode
/// changes first, none of them counted toward [`FILES_SHOWN`], then plain files up to it.
fn brief_files(files: &[crate::shell::pages::task_page::ChangedFile]) -> (Vec<&crate::shell::pages::task_page::ChangedFile>, usize) {
    let (changed_mode, plain): (Vec<_>, Vec<_>) = files.iter().partition(|(.., mode)| mode.is_some());
    let more = plain.len().saturating_sub(FILES_SHOWN);
    (changed_mode.into_iter().chain(plain.into_iter().take(FILES_SHOWN)).collect(), more)
}

/// "Dec 13, 19:44" (or "19:44" today), for the line that starts the chat.
fn day_time(secs: u64, now: u64) -> String {
    let words = clock(secs, now);
    match words.rsplit_once(' ') {
        Some((day, time)) if day.contains(' ') => format!("{day}, {time}"),
        _ => words,
    }
}

/// "Dec 13 · 19:58" (or "19:58" today), for the delivered card's corner.
fn day_dot_time(secs: u64, now: u64) -> String {
    let words = clock(secs, now);
    match words.rsplit_once(' ') {
        Some((day, time)) if day.contains(' ') => format!("{day} · {time}"),
        _ => words,
    }
}

/// "Dec 12" (or "today"), for "Asked by you · Dec 12".
fn day_only(secs: u64, now: u64) -> String {
    let words = clock(secs, now);
    match words.rsplit_once(' ') {
        Some((day, _)) if day.contains(' ') => day.to_string(),
        _ => t!("time.today").into_owned(),
    }
}

/// The delivered result as its done report gives it: a title (its first heading, else the task's
/// id and title), its summary (the first paragraph after that, plain), and the checks it ran (its
/// ticked task-list lines, "- [x] Markdown lint clean"). Nothing is made up: no report, no summary.
#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct Delivered {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub checks: Vec<String>,
}

pub(in crate::shell) fn delivered(report: Option<&str>) -> Delivered {
    let Some(report) = report.map(str::trim).filter(|report| !report.is_empty()) else { return Delivered::default() };
    let mut out = Delivered::default();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut fenced = false;
    for line in report.lines() {
        let line = line.trim();
        if line.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        if let Some(check) = line.strip_prefix("- [x] ").or_else(|| line.strip_prefix("- [X] ")).or_else(|| line.strip_prefix("* [x] ")) {
            out.checks.push(crate::shell::organisms::markdown::plain_line(check));
            continue;
        }
        if let Some(heading) = line.strip_prefix('#') {
            if out.title.is_none() && out.summary.is_none() && paragraph.is_empty() {
                out.title = Some(crate::shell::organisms::markdown::plain_line(heading.trim_start_matches('#').trim()));
            }
            continue;
        }
        if out.summary.is_none() {
            let list = line.starts_with("- ") || line.starts_with("* ") || line.starts_with("| ");
            if line.is_empty() || list {
                if !paragraph.is_empty() {
                    out.summary = Some(crate::shell::organisms::markdown::plain_line(&paragraph.join(" ")));
                }
            } else {
                paragraph.push(line);
            }
        }
    }
    if out.summary.is_none() && !paragraph.is_empty() {
        out.summary = Some(crate::shell::organisms::markdown::plain_line(&paragraph.join(" ")));
    }
    out.summary = out.summary.map(|summary| crate::shell::organisms::markdown::clip(&summary, 420)).filter(|summary| !summary.is_empty());
    out
}

impl Shell {
    /// The name the page's scroll and draft are kept under: the task, and the session shown.
    pub(in crate::shell) fn tp_slot(&self, data: &TaskPageData) -> String {
        let session = self.tp.session.as_ref().map(|key| key.slot()).unwrap_or_default();
        format!("{}/{}/{session}", data.project_id, data.task.key)
    }

    /// The page's scroll for the task and session shown. A first visit lands on the brief; what
    /// arrives follows you down only while you are at the bottom (or just wrote).
    pub(in crate::shell) fn tp_scroll(&self, data: &TaskPageData, rows: u64, newest_yours: bool) -> ScrollHandle {
        let slot = self.tp_slot(data);
        let mut scrolls = self.tp.scrolls.borrow_mut();
        // A session you open lands on its conversation (the brief stays above it); the task itself
        // lands on its brief.
        let session = self.tp.session.is_some();
        let scroll = scrolls.entry(slot).or_insert_with(|| {
            let handle = ScrollHandle::new();
            if session {
                handle.scroll_to_bottom();
            }
            TaskScroll { handle, rows, pinned: session, last: 0.0 }
        });
        let scrolled = -f32::from(scroll.handle.offset().y);
        let max = f32::from(scroll.handle.max_offset().y);
        // Stuck to the bottom, it stays stuck while steps, an answer or a card grow under it;
        // only scrolling up lets go.
        scroll.pinned = crate::shell::molecules::chat_scroll::sticks(scroll.pinned, scroll.last, scrolled, max);
        scroll.last = scrolled;
        if scroll.rows != rows {
            scroll.rows = rows;
            if scroll.pinned || crate::shell::molecules::chat_scroll::follows(scrolled, max, newest_yours) {
                scroll.handle.scroll_to_bottom();
                scroll.pinned = true;
            }
        }
        scroll.handle.clone()
    }

    /// Whether the brief's title has scrolled under the header: the header then condenses.
    pub(in crate::shell) fn tp_condensed(&self, data: &TaskPageData) -> bool {
        let slot = self.tp_slot(data);
        let Some(scroll) = self.tp.scrolls.borrow().get(&slot).cloned() else { return false };
        let title = self.tp.title_h.get();
        title > 0.0 && -f32::from(scroll.handle.offset().y) > BRIEF_TOP + title
    }

    /// Back to the brief, from the condensed header's title.
    pub(in crate::shell) fn scroll_to_brief(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.tp.data.as_ref() else { return };
        if let Some(scroll) = self.tp.scrolls.borrow().get(&self.tp_slot(data)) {
            scroll.handle.set_offset(point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    /// Down to the chat's live turn, from the brief's live line.
    pub(in crate::shell) fn jump_to_chat(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.tp.data.as_ref() else { return };
        if let Some(scroll) = self.tp.scrolls.borrow().get(&self.tp_slot(data)) {
            scroll.handle.scroll_to_bottom();
        }
        cx.notify();
    }

    /// The header's left: "forge / OPN-2" while the brief's title shows, else the strip's id,
    /// title and status chip, which slide in (150ms, a 4px rise). The title scrolls back up.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn task_header_lead(&self, company: &CompanyView, data: &TaskPageData, state: &TaskState, condensed: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let task = &data.task;
        let id = task.id.clone().unwrap_or_else(|| format!("#{}", task.key));
        if !condensed {
            let project = company.projects.iter().find(|project| project.id == data.project_id).map(|project| project.name.clone()).unwrap_or_else(|| data.project_id.clone());
            return div().flex_1().min_w(px(110.0)).overflow_hidden().child(probed_shrink(
                "tp-crumb",
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .whitespace_nowrap()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(gpui::rgb(0x8E8D91))
                    .child({
                        // The project's folder opens its page.
                        let id = data.project_id.clone();
                        probed(
                            "tp-crumb-project",
                            div()
                                .id("tp-crumb-project")
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .cursor_pointer()
                                .hover(|this| this.text_color(theme.foreground))
                                .child(icon(FOLDER).size(px(14.0)).text_color(theme.muted_foreground))
                                .child(div().min_w_0().truncate().child(project))
                                .on_click(cx.listener(move |this, _, _, cx| this.open_project_page(&id, cx))),
                        )
                    })
                    .child(div().flex_none().text_color(gpui::rgb(0x3A3A3D)).child("/"))
                    .child(crate::shell::atoms::task_key::task_key(id, px(12.5)).text_color(gpui::rgb(0xAAA9AD))),
            ))
            .into_any_element();
        }
        let title = div()
            .id("tp-strip-title")
            .min_w_0()
            .truncate()
            .text_size(px(15.0))
            .font_weight(FontWeight::BOLD)
            .text_color(gpui::rgb(0xF6F5F4))
            .cursor_pointer()
            .child(task.title.clone())
            .on_click(cx.listener(|this, _, _, cx| this.scroll_to_brief(cx)));
        let strip = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.0))
            .whitespace_nowrap()
            .child(crate::shell::atoms::task_key::task_key(id, px(12.5)).text_color(gpui::rgb(0xAAA9AD)))
            .child(probed_shrink("tp-strip-title", title))
            .child(div().flex_none().child(state_badge(state, "tp-strip-state", theme, cx)));
        div().flex_1().min_w(px(180.0)).overflow_hidden().child(probed_shrink(
            "tp-strip",
            strip.with_animation(
                "tp-strip-in",
                gpui::Animation::new(std::time::Duration::from_millis(150)).with_easing(gpui::ease_out_quint()),
                |strip, delta| strip.opacity(delta).mt(px(4.0 * (1.0 - delta))),
            ),
        ))
        .into_any_element()
    }

    /// The header's action slot: Approve & mark done while the task is in review, a ghost
    /// Reopen once it is done, nothing otherwise (nothing greyed out).
    pub(in crate::shell) fn task_action_slot(&self, status: TaskStatus, cx: &mut Context<Self>) -> Option<AnyElement> {
        match status {
            TaskStatus::Review => {
                // In a project that lands on main the button says that is what approving does.
                // It names the branch, read with the task: the one the approval is bound to.
                let label = match (self.shown_task_lands(), self.tp.landing) {
                    (Some(base), true) => t!("brief.landing", base = base),
                    (Some(base), false) => t!("brief.approve_land", base = base),
                    (None, _) => t!("brief.approve_done"),
                };
                Some(probed(
                    "tp-approve",
                    Button::new("tp-approve", label)
                        .size(ButtonSize::Sm)
                        .rounded_full()
                        .height(px(30.0))
                        .padding_x(px(14.0))
                        .leading(icon(CHECK).size(px(14.0)).text_color(brand::ink()))
                        .disabled(self.tp.landing)
                        .on_click(cx.listener(|this, _, _, cx| this.approve_review(cx))),
                ))
            },
            // To do, for a hired bot: Start, as the chat card's.
            TaskStatus::Todo => {
                let company = self.current_company()?;
                let fox = self.tp.data.as_ref()?.task.fox.clone()?;
                company.profile(&fox).filter(|fox| !fox.pending)?;
                let starting = self.tp.starting;
                Some(probed(
                    "tp-start",
                    Button::new("tp-start", t!("chat.start"))
                        .size(ButtonSize::Sm)
                        .rounded_full()
                        .height(px(30.0))
                        .padding_x(px(14.0))
                        .disabled(starting)
                        .on_click(cx.listener(|this, _, _, cx| this.start_shown_task(cx))),
                ))
            },
            TaskStatus::Done => Some(probed(
                "tp-reopen",
                Button::new("tp-reopen", t!("brief.reopen"))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .leading(icon(ROTATE_CCW).size(px(14.0)).text_color(crate::tokens::theme::ActiveTheme::theme(&**cx).foreground))
                    .on_click(cx.listener(|this, _, _, cx| this.reopen_review(cx))),
            )),
            _ => None,
        }
    }

    /// The brief: title and meta line, the live line, the description, the delivered result and
    /// sub-tasks.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn task_brief(&self, company: &CompanyView, data: &TaskPageData, state: &TaskState, run: Option<&RunView>, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let task = &data.task;
        let title_h = self.tp.title_h.clone();
        let title = div()
            .w_full()
            .text_size(px(26.0))
            .line_height(px(32.0))
            .font_weight(FontWeight::BOLD)
            .text_color(gpui::rgb(0xF6F5F4))
            .child(selectable_text::text(&self.ch.select, "tp-title", gpui::StyledText::new(SharedString::from(task.title.clone()))));
        let head = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            // The title's height decides where the header condenses.
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(first) = bounds.first() {
                    title_h.set(f32::from(first.size.height));
                }
            })
            .child(probed("tp-brief-title", title))
            .child(self.task_meta(company, data, state, now, theme, cx));
        let description = (!task.body.trim().is_empty()).then(|| {
            let body = self.doc_text("tp-desc", task.body.trim(), Some(company), theme, cx);
            probed(
                "tp-desc",
                div().w_full().max_w(px(640.0)).text_size(px(14.5)).line_height(px(23.0)).text_color(gpui::rgb(0xE8E7EA)).child(selectable_text::area(&self.ch.select, "tp-desc", body, cx)),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(head)
            .children(self.live_line(company, data, run, now, theme, cx))
            .children(description)
            .children(self.delivered_card(company, data, now, theme, cx))
            .child(self.brief_subtasks(company, data, now, theme, cx))
            .into_any_element()
    }

    /// The sub-tasks section (tdc-panel's), which scrolls itself into view when its add row opens
    /// (S, the dashed row or + Add) so the row and its hint line show.
    fn brief_subtasks(&self, company: &CompanyView, data: &TaskPageData, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.tp.subs.add.is_some();
        let opened = open && !self.tp.sub_add_open.get();
        self.tp.sub_add_open.set(open);
        let handle = self.tp.scrolls.borrow().get(&self.tp_slot(data)).map(|scroll| scroll.handle.clone());
        div()
            .w_full()
            .when_some(handle.filter(|_| opened), |this, handle| {
                this.on_children_prepainted(move |bounds, window, _| {
                    let (Some(section), view) = (bounds.first(), handle.bounds()) else { return };
                    // Its bottom (the add row and hint) 24px above the scroll's bottom edge.
                    let below = section.bottom() + px(24.0) - view.bottom();
                    if below > px(0.0) {
                        let offset = handle.offset();
                        handle.set_offset(point(offset.x, offset.y - below));
                        window.refresh();
                    }
                })
            })
            .child(self.task_subtasks(company, now, theme, cx))
            .into_any_element()
    }

    /// "[In review] Asked by you · Dec 12 · [folder] forge · Goal: 3 merged PRs by Dec 31".
    fn task_meta(&self, company: &CompanyView, data: &TaskPageData, state: &TaskState, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let task = &data.task;
        let dot = || div().flex_none().text_color(gpui::rgb(0x3A3A3D)).child("·");
        let created = data.events.iter().find(|event| event.verb == verb::CREATED);
        let asked_at = created.and_then(|event| loomfox_core::time::parse_rfc3339(&event.ts)).or_else(|| loomfox_core::time::parse_rfc3339(&task.created));
        let asked = match (created.map(|event| event.by.as_str()), asked_at) {
            (Some(by), Some(at)) => {
                let who = if by == GOD { t!("tasks.you_lower").into_owned() } else { company.profile(by).map(|fox| fox.name.clone()).unwrap_or_else(|| by.to_string()) };
                Some(t!("brief.asked_by", who = who, day = day_only(at, now)).into_owned())
            },
            (None, Some(at)) => Some(t!("brief.asked", day = day_only(at, now)).into_owned()),
            _ => None,
        };
        let project = company.projects.iter().find(|project| project.id == data.project_id).map(|project| project.name.clone());
        let goal = task.goal.and_then(|n| company.home.goals.iter().find(|goal| goal.n == n)).map(|goal| t!("brief.goal", goal = goal.title).into_owned());
        let mut parts: Vec<AnyElement> = Vec::new();
        parts.push(div().flex_none().child(state_badge(state, "tp-meta-state", theme, cx)).into_any_element());
        let mut first = true;
        for part in [
            asked.map(|asked| div().flex_none().child(asked).into_any_element()),
            project.map(|name| {
                let id = data.project_id.clone();
                probed(
                    "tp-meta-project",
                    div()
                    .id("tp-meta-project")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .hover(|this| this.text_color(theme.foreground))
                    .child(icon(FOLDER).size(px(13.0)).text_color(theme.muted_foreground))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| this.open_project_page(&id, cx))),
                )
                .into_any_element()
            }),
            goal.map(|goal| div().min_w_0().truncate().child(goal).into_any_element()),
        ]
        .into_iter()
        .flatten()
        {
            if !first {
                parts.push(dot().into_any_element());
            }
            first = false;
            parts.push(part);
        }
        probed(
            "tp-meta",
            div().min_w_0().flex().items_center().gap(px(10.0)).whitespace_nowrap().overflow_hidden().text_size(px(13.0)).text_color(gpui::rgb(0x8E8D91)).children(parts),
        )
    }

    /// While its bot works: "Nadia is working · 6m  Writing docs/pr-checklist.md · step 4 of 7"
    /// and Jump to chat, which goes down to its live turn.
    fn live_line(&self, company: &CompanyView, data: &TaskPageData, run: Option<&RunView>, now: u64, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let run = run.filter(|run| run.reachable && matches!(run.state, TaskState::Working { .. }))?;
        let name = run.fox.as_deref().map(|fox| company.profile(fox).map(|fox| fox.name.clone()).unwrap_or_else(|| fox.to_string())).unwrap_or_else(|| t!("brief.its_bot").into_owned());
        let since = run.session.turn_started.unwrap_or(run.started);
        let elapsed = crate::shell::organisms::ai::task_sessions::short_elapsed(now.saturating_sub(since));
        let (step, of) = self.live_step(company, data, &run.file);
        let doing = match (step, of) {
            (Some(step), Some(of)) => Some(format!("{step} · {of}")),
            (Some(step), None) => Some(step),
            (None, Some(of)) => Some(of),
            (None, None) => None,
        };
        Some(probed(
            "tp-live",
            div()
                .w_full()
                .h(px(36.0))
                .pl(px(12.0))
                .pr(px(6.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(gpui::rgba(0xF5B83D47))
                .bg(gpui::rgb(0x120F08))
                .child(crate::shell::molecules::chat::spin("tp-live-spin", theme, cx))
                .child(div().flex_none().whitespace_nowrap().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(brand::working()).child(t!("brief.is_working", name = name, elapsed = elapsed)))
                .children(doing.map(|doing| div().min_w_0().truncate().text_size(px(13.0)).text_color(gpui::rgb(0xAAA9AD)).child(doing)))
                .child(div().flex_1())
                .child(probed(
                    "tp-jump-chat",
                    Button::new("tp-jump-chat", t!("brief.jump_chat")).variant(ButtonVariant::Outline).size(ButtonSize::Xs).rounded_full().on_click(cx.listener(|this, _, _, cx| this.jump_to_chat(cx))),
                )),
        ))
    }

    /// What came back, while the task is in review or done: who sent it and when, its summary,
    /// its pull request, branch and files as rows, the checks it ran, and once approved who
    /// approved it. Only rows the task has data for.
    fn delivered_card(&self, company: &CompanyView, data: &TaskPageData, now: u64, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let task = &data.task;
        if !matches!(task.status, TaskStatus::Review | TaskStatus::Done) {
            return None;
        }
        let id = task.id.clone().unwrap_or_else(|| format!("#{}", task.key));
        let report = delivered(data.report.as_deref());
        let sent = data.events.iter().rev().find(|event| event.verb == verb::REVIEW);
        let done = (task.status == TaskStatus::Done).then(|| data.events.iter().rev().find(|event| event.verb == verb::DONE)).flatten();
        let worker = task.fox.as_deref();
        let summary = report.summary.clone().or_else(|| {
            data.runs.last().and_then(|run| crate::shell::molecules::task_state::run_said(&run.session)).filter(|said| *said != task.title)
        });
        let mut rows: Vec<AnyElement> = Vec::new();
        let row = |key: &str, glyph: &'static [u8]| {
            div()
                .id(SharedString::from(key.to_string()))
                .h(px(38.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .whitespace_nowrap()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(gpui::rgb(0xE8E7EA))
                .child(icon(glyph).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)))
        };
        if let Some(n) = task.pr {
            let name = match &data.github {
                Some(repo) => format!("{repo} #{n}"),
                None => format!("#{n}"),
            };
            let url = data.github.as_ref().map(|repo| format!("https://github.com/{repo}/pull/{n}"));
            rows.push(probed(
                "tp-dv-pr",
                row("tp-dv-pr", GIT_PULL_REQUEST)
                    .child(div().flex_none().child(name))
                    .child(div().flex_1())
                    .children(url.map(|url| {
                        div()
                            .id("tp-dv-pr-open")
                            .flex_none()
                            .cursor_pointer()
                            .child(icon(EXTERNAL_LINK).size(px(13.0)).text_color(gpui::rgb(0x8E8D91)))
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                    })),
            ));
        }
        if let Some(branch) = task.branch.as_ref().filter(|_| task.started()) {
            let base = task.base.clone().unwrap_or_else(|| t!("brief.its_base").into_owned());
            let ahead = data.ahead.map(|n| t!("brief.ahead", commits = crate::i18n::count(n, "brief.commits"), base = base).into_owned());
            rows.push(probed(
                "tp-dv-branch",
                row("tp-dv-branch", GIT_BRANCH)
                    .child(div().min_w_0().truncate().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(12.5)).child(branch.clone()))
                    .child(div().flex_1())
                    .children(ahead.map(|ahead| div().flex_none().font_weight(FontWeight::NORMAL).text_size(px(12.5)).text_color(gpui::rgb(0x8E8D91)).child(ahead))),
            ));
        }
        let files = data.files.clone().unwrap_or_default();
        // Every file whose mode changes (made executable, turned into a link) is listed, first
        // and outside the cap: Approve lands it, so it is never behind "N more files".
        let (shown, hidden) = brief_files(&files);
        for (ix, (path, added, removed, mode)) in shown.into_iter().enumerate() {
            let counts = div()
                .flex_none()
                .flex()
                .gap(px(8.0))
                .font_weight(FontWeight::NORMAL)
                .text_size(px(12.5))
                .when(*added > 0, |this| this.child(div().text_color(gpui::rgb(0x9FD8A8)).child(format!("+{added}"))))
                .when(*removed > 0, |this| this.child(div().text_color(gpui::rgb(0xF26D6D)).child(format!("−{removed}"))));
            let key = format!("tp-dv-file-{ix}");
            let line = match mode {
                // The path and the mode on their own wrapping lines: a long link target never
                // pushes the path out of view, and neither is cut.
                Some(mode) => row(&key, FILE)
                    .flex_1()
                    .min_w_0()
                    .h_auto()
                    .min_h(px(38.0))
                    .py(px(8.0))
                    .items_start()
                    .whitespace_normal()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .font_family(crate::tokens::fonts::SANS)
                            .font_features(crate::tokens::fonts::numeric())
                            .text_size(px(12.5))
                            .child(div().min_w_0().whitespace_normal().child(path.clone()))
                            .child(
                                div()
                                    .id(SharedString::from(format!("tp-dv-mode-{ix}")))
                                    .min_w_0()
                                    .whitespace_normal()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(crate::tokens::brand::apricot())
                                    .child(crate::shell::organisms::diff_view::mode_label(mode)),
                            ),
                    )
                    .child(counts),
                None => row(&key, FILE)
                    .child(div().min_w_0().truncate().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(12.5)).child(path.clone()))
                    .child(div().flex_1())
                    .child(counts),
            };
            rows.push(probed(key, line));
        }
        if hidden > 0 {
            rows.push(row("tp-dv-more", FILE).text_color(gpui::rgb(0x8E8D91)).font_weight(FontWeight::NORMAL).child(crate::i18n::count(hidden, "brief.more_files")).into_any_element());
        }
        let rows = (!rows.is_empty()).then(|| {
            let count = rows.len();
            div()
                .rounded(px(14.0))
                .border_1()
                .border_color(gpui::rgb(0x232326))
                .overflow_hidden()
                .flex()
                .flex_col()
                .children(rows.into_iter().enumerate().map(move |(ix, row)| div().when(ix > 0 && ix < count, |this| this.border_t_1().border_color(gpui::rgb(0x1D1D20))).child(row)))
        });
        let checks = (!report.checks.is_empty()).then(|| {
            probed(
                "tp-dv-checks",
                div().flex().flex_wrap().gap_x(px(16.0)).gap_y(px(6.0)).text_size(px(13.0)).text_color(gpui::rgb(0xCFCFD2)).children(report.checks.iter().map(|check| {
                    div().flex().items_center().gap(px(6.0)).child(icon(CHECK).size(px(13.0)).text_color(gpui::rgb(0x9FD8A8))).child(check.clone())
                })),
            )
        });
        let head = {
            let name = worker.map(|fox| company.profile(fox).map(|profile| profile.name.clone()).unwrap_or_else(|| fox.to_string()));
            let face = worker.and_then(|fox| company.profile(fox)).map(|profile| fox_avatar(&profile.name, profile.portrait.as_ref(), 18.0));
            let when = sent.and_then(|event| loomfox_core::time::parse_rfc3339(&event.ts)).map(|at| day_dot_time(at, now));
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(13.0))
                .text_color(gpui::rgb(0x8E8D91))
                .children(face)
                .children(name.clone().map(|name| div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xF6F5F4)).child(name)))
                .child(div().min_w_0().truncate().child(if name.is_some() { t!("brief.sent_review_lower") } else { t!("brief.sent_review") }))
                .child(div().flex_1())
                .children(when.map(|when| div().flex_none().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(11.5)).child(when)))
        };
        let title = report.title.clone().unwrap_or_else(|| format!("{id}: {}", task.title));
        let footer = (task.status == TaskStatus::Done).then(|| {
            let (who, at) = match done {
                Some(event) if event.by == GOD => (t!("brief.approved_by_you").into_owned(), loomfox_core::time::parse_rfc3339(&event.ts)),
                Some(event) => (
                    t!("brief.done_by", who = company.profile(&event.by).map(|fox| fox.name.clone()).unwrap_or_else(|| event.by.clone())).into_owned(),
                    loomfox_core::time::parse_rfc3339(&event.ts),
                ),
                None => (t!("brief.marked_done").into_owned(), None),
            };
            let tail = match at {
                Some(at) => t!("brief.tail_at", at = clock(at, now), id = id).into_owned(),
                None => t!("brief.tail", id = id).into_owned(),
            };
            probed(
                "tp-dv-approved",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(gpui::rgb(0x1D1D20))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(gpui::rgb(0xAAA9AD))
                    .child(crate::shell::glyph_mark(Glyph::Done, 13.0, "tp-dv-approved-mark", theme, cx))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xF6F5F4)).child(who))
                    .child(div().min_w_0().truncate().font_weight(FontWeight::NORMAL).child(tail)),
            )
        });
        let has_more = summary.is_some() || rows.is_some() || checks.is_some() || done.is_some();
        // Done with nothing that came back to show: no card.
        if task.status == TaskStatus::Done && !has_more {
            return None;
        }
        Some(probed(
            "tp-delivered",
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .pt(px(16.0))
                .px(px(16.0))
                .pb(px(14.0))
                .rounded(px(18.0))
                .border_1()
                .border_color(gpui::rgb(0x2A2A2D))
                .bg(gpui::rgb(0x0F0F11))
                .child(head)
                .child(div().text_size(px(15.5)).line_height(px(22.0)).font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xF6F5F4)).child(title))
                .children(summary.map(|summary| div().mt(px(-6.0)).max_w(px(620.0)).text_size(px(13.5)).line_height(px(21.0)).text_color(gpui::rgb(0xD9D8DC)).child(summary)))
                .children(rows)
                .children(checks)
                .children(footer),
        ))
    }

    /// The chat part, under the brief: a hairline, then the switcher (three or more sessions)
    /// and the open session's line, or "Nadia picked up OPN-2" for the assignee's chat, then its
    /// conversation, with the bots' mail to you about the task (`mail`) in it by time, and how
    /// it ended.
    pub(in crate::shell) fn task_chat_part(&self, company: &CompanyView, data: &TaskPageData, mail: &[Mail], now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let list = self.task_session_list(data);
        let mut parts: Vec<AnyElement> = vec![div().h(px(1.0)).mt(px(4.0)).mb(px(-4.0)).bg(gpui::rgb(0x1F1F22)).into_any_element()];
        if list.len() >= SWITCHER_FROM {
            parts.push(self.session_switcher(company, &list, now, theme, cx));
        }
        let open = list.iter().find(|session| self.session_shown(session));
        let show_line = open.is_some_and(|session| !session.main() || list.len() >= SWITCHER_FROM);
        if let Some(session) = open.filter(|_| show_line) {
            parts.push(self.session_line(company, data, session, list.len(), now, theme, cx));
        }
        // With no thread drawn, the mail still shows (it is read once drawn), under the line.
        let mail_alone = |this: &Self, cx: &mut Context<Self>| -> Vec<AnyElement> { mail.iter().enumerate().map(|(n, one)| this.task_mail_row(company, one, n, theme, cx)).collect() };
        match (&self.tp.session, open) {
            (Some(_), Some(session)) => {
                match &self.tp.session_data {
                    Some(shown) => {
                        let thread = self.task_thread(company, shown, mail, now, theme, cx);
                        parts.push(selectable_text::area(&self.ch.select, "tp-session-chat", thread, cx));
                        parts.extend(self.session_end_row(shown, session, theme, cx));
                    },
                    None => {
                        parts.push(quiet(&t!("brief.loading_session"), theme));
                        parts.extend(mail_alone(self, cx));
                    },
                }
            },
            (Some(_), None) => {
                parts.push(quiet(&t!("brief.session_gone"), theme));
                parts.extend(mail_alone(self, cx));
            },
            (None, _) => {
                if !show_line && let Some(line) = self.picked_up_line(company, data, now) {
                    parts.push(line);
                }
                // Another bot's session on this same task has its own conversation: the main chat
                // is the assignee's.
                let others: Vec<String> =
                    list.iter().filter(|session| !session.main() && session.task == data.task.key).map(|session| session.fox.clone()).collect();
                let main_only = (!others.is_empty()).then(|| {
                    let runs = data.runs.iter().filter(|run| !run.session.fox.as_ref().is_some_and(|fox| others.contains(fox))).cloned().collect();
                    let chat = data.chat.iter().filter(|message| !others.contains(&message.by)).cloned().collect();
                    TaskPageData::of_session(data.project_id.clone(), data.task.clone(), chat, runs, data.events.clone(), data.company.clone())
                });
                let thread = self.task_thread(company, main_only.as_ref().unwrap_or(data), mail, now, theme, cx);
                parts.push(selectable_text::area(&self.ch.select, "tp-chat", thread, cx));
                parts.extend(self.approved_row(data, now));
            },
        }
        div().flex().flex_col().gap(px(24.0)).children(parts).into_any_element()
    }

    /// "[face] Nadia picked up OPN-2 · Dec 13, 19:44": when the assignee's first run began.
    fn picked_up_line(&self, company: &CompanyView, data: &TaskPageData, now: u64) -> Option<AnyElement> {
        let task = &data.task;
        let fox = task.fox.as_deref()?;
        let started = data.runs.iter().filter(|run| run.session.fox.as_deref() == Some(fox)).map(|run| run.session.started).min()?;
        let profile = company.profile(fox);
        let name = profile.map(|fox| fox.name.clone()).unwrap_or_else(|| fox.to_string());
        let id = task.id.clone().unwrap_or_else(|| format!("#{}", task.key));
        Some(probed(
            "tp-picked-up",
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.5))
                .text_color(gpui::rgb(0x8E8D91))
                .child(fox_avatar(&name, profile.and_then(|fox| fox.portrait.as_ref()), 16.0))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(gpui::rgb(0xCFCFD2)).child(name))
                .child(div().min_w_0().truncate().child(t!("brief.picked_up", id = id, at = day_time(started, now)))),
        ))
    }

    /// The quiet row at the chat's end once you approved it: "You approved OPN-2 · 20:14".
    fn approved_row(&self, data: &TaskPageData, now: u64) -> Option<AnyElement> {
        let task = &data.task;
        if task.status != TaskStatus::Done {
            return None;
        }
        let event = data.events.iter().rev().find(|event| event.verb == verb::DONE).filter(|event| event.by == GOD)?;
        let at = loomfox_core::time::parse_rfc3339(&event.ts)?;
        let id = task.id.clone().unwrap_or_else(|| format!("#{}", task.key));
        Some(probed(
            "tp-approved-row",
            div().text_size(px(12.5)).text_color(gpui::rgb(0x8E8D91)).child(t!("brief.you_approved", id = id, at = clock(at, now))),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::pages::task_page::move_to;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use loomfox_core::task::{self, NewTask, Task};
    use std::path::{Path, PathBuf};
    use loomfox_core::fox::GOD;

    /// A Loomfox folder with one company, its bots Nadia (the assignee) and Theo, and a folder
    /// project with Nadia's task OPN-1 at `status`: (dir, root, project, task).
    fn page_root(status: TaskStatus) -> (tempfile::TempDir, PathBuf, loomfox_core::Project, Task) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/opn");
        let folder = company.join("projects/forge");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
        for (id, name) in [("nadia", "Nadia"), ("theo", "Theo"), ("mira", "Mira")] {
            std::fs::create_dir_all(company.join(format!("foxes/{id}/memories"))).unwrap();
            std::fs::write(company.join(format!("foxes/{id}/fox.toml")), format!("name = \"{name}\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n")).unwrap();
        }
        std::fs::write(folder.join("project.toml"), "name = \"forge\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(folder);
        let made = task::create(&project, &NewTask { title: "PR-readiness checklist".into(), fox: Some("nadia".into()), ..NewTask::default() }).unwrap();
        let made = if status == TaskStatus::Todo { made } else { move_to(&project, &made, status).unwrap() };
        (dir, root, project, made)
    }

    /// A finished run of `fox`'s with `agent` on task `key`, in conversation `conversation`.
    fn ended_run(project: &loomfox_core::Project, n: u32, fox: &str, agent: &str, key: &str, conversation: &str, at: u64) {
        let ts = |secs: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs));
        let sessions = project.path.join("sessions");
        std::fs::create_dir_all(sessions.join("runs")).unwrap();
        let file = sessions.join(format!("run-{n}.jsonl"));
        let lines = [
            format!(r#"{{"ts":"{}","event":"start","session":"run-{n}","agent":"{agent}","fox":"{fox}","project":"forge","task":"{key}","conversation":"{conversation}"}}"#, ts(at)),
            format!(r#"{{"ts":"{}","event":"status","status":"ready","detail":"Stop"}}"#, ts(at + 60)),
            format!(r#"{{"ts":"{}","event":"exit","code":0}}"#, ts(at + 61)),
        ];
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
    }

    /// The app on `root`'s company, with task `key` open, drawn.
    /// A file made executable or turned into a link is listed even past the cap, first, and
    /// never counted among "N more files": Approve lands it.
    #[test]
    fn a_mode_change_is_listed_past_the_file_cap() {
        use loomfox_core::review::ModeChange;
        let mut files: Vec<crate::shell::pages::task_page::ChangedFile> =
            (0..super::FILES_SHOWN + 3).map(|n| (format!("docs/n{n}.md"), 1, 0, None)).collect();
        files.push(("run.sh".into(), 0, 0, Some(ModeChange::NowExecutable)));
        files.push(("z/link".into(), 1, 0, Some(ModeChange::SymlinkTo("/a/very/long/target".repeat(8)))));
        let (shown, more) = super::brief_files(&files);
        let paths: Vec<&str> = shown.iter().map(|(path, ..)| path.as_str()).collect();
        assert_eq!(&paths[..2], ["run.sh", "z/link"]);
        assert_eq!(shown.len(), 2 + super::FILES_SHOWN);
        assert_eq!(more, 3, "only plain files are counted");
    }

    fn open_page<'a>(cx: &'a mut TestAppContext, root: &Path, key: &str) -> (gpui::Entity<Shell>, &'a mut VisualTestContext) {
        cx.update(crate::tokens::theme::init);
        let root = root.to_path_buf();
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        let key = key.to_string();
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
            shell.open_task_page("forge", &key, window, cx);
        });
        cx.run_until_parked();
        (shell, cx)
    }

    fn shown(cx: &mut VisualTestContext, name: &'static str) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(name).is_some()
    }

    fn click(cx: &mut VisualTestContext, name: &'static str) {
        let bounds = cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn status_on_disk(project: &loomfox_core::Project, key: &str) -> TaskStatus {
        task::list(project, &[], &|fox| fox.to_string()).into_iter().find(|task| task.key == key).unwrap().status
    }

    #[gpui::test]
    fn approve_sits_in_the_header_only_in_review_and_reopen_only_once_done(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = page_root(TaskStatus::Review);
        let (shell, cx) = open_page(cx, &root, &made.key);
        assert!(shown(cx, "tp-approve"), "In review: Approve & mark done in the header");
        assert!(!shown(cx, "tp-reopen"));
        assert!(!shown(cx, "tp-review") && !shown(cx, "tp-request-changes"), "no review banner, no Request changes");
        assert!(shown(cx, "tp-delivered"), "the delivered card while in review");
        assert!(shown(cx, "tp-brief-title"), "the brief on top");
        assert!(shown(cx, "tp-crumb"), "the crumb in the header while the title shows");
        assert_eq!(shell.read_with(cx, |shell, cx| shell.tp.reply.read(cx).placeholder_text()), "Ask Nadia for changes…");

        // One click, no dialog: Done everywhere, and the quiet row says who approved it.
        click(cx, "tp-approve");
        assert_eq!(status_on_disk(&project, &made.key), TaskStatus::Done);
        assert!(shown(cx, "tp-reopen") && !shown(cx, "tp-approve"), "Done: a ghost Reopen in its place");
        assert!(shown(cx, "tp-approved-row") && shown(cx, "tp-dv-approved"));
        assert_eq!(shell.read_with(cx, |shell, cx| shell.tp.reply.read(cx).placeholder_text()), "Message Nadia about OPN-1");

        // Reopen: back in review, and it wakes nobody.
        click(cx, "tp-reopen");
        assert_eq!(status_on_disk(&project, &made.key), TaskStatus::Review);
        let company = root.join("globes/demo/companies/opn");
        assert!(loomfox_core::dispatch::list(&loomfox_core::Company::open(&company).unwrap()).is_empty(), "reopening starts no run");
        assert!(shown(cx, "tp-approve"));
    }

    /// `page_root`'s company with a code project `forge` instead (Land on main when approved
    /// `on`), and Nadia's task in review with `file` committed on its branch.
    fn code_root(on: bool, file: &str) -> (tempfile::TempDir, PathBuf, loomfox_core::Project, Task) {
        let (dir, root, folder, _) = page_root(TaskStatus::Todo);
        // Loomfox's own state (trust, the recorded land-on-main choice) stays in the test folder.
        loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        std::fs::remove_dir_all(&folder.path).unwrap();
        let company = root.join("globes/demo/companies/opn");
        let new = loomfox_core::project::NewProject {
            name: "forge".into(),
            kind: loomfox_core::project::ProjectKind::Code,
            source: loomfox_core::project::Source::Init,
            lead: None,
            trust_hooks: false,
        };
        let project = loomfox_core::project::create_project(&company, &new, &mut |_| {}).unwrap();
        let project = loomfox_core::project::set_land_on_main(&company, &project.id, on).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=Ren", "-c", "user.email=ren@kitsune.studio", "-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let made = task::create(&project, &NewTask { title: "Add terms page".into(), fox: Some("nadia".into()), ..NewTask::default() }).unwrap();
        let made = task::start(&project, &made).unwrap();
        std::fs::write(made.dir.join(file), "from the task\n").unwrap();
        git(&made.dir, &["add", "-A"]);
        git(&made.dir, &["commit", "-qm", "Terms"]);
        let made = move_to(&project, &made, TaskStatus::Review).unwrap();
        if file == "README.md" {
            // Main changed the same file meanwhile: the two can't merge cleanly.
            let repo = project.path.join("repo");
            std::fs::write(repo.join(file), "from main\n").unwrap();
            git(&repo, &["add", "-A"]);
            git(&repo, &["commit", "-qm", "Main's change"]);
        }
        (dir, root, project, made)
    }

    #[gpui::test]
    fn in_a_project_that_lands_on_main_approve_says_so_and_lands_it(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = code_root(true, "terms.md");
        let (shell, cx) = open_page(cx, &root, &made.key);
        assert!(shown(cx, "tp-approve"));
        let target = shell.read_with(cx, |shell, _| shell.shown_task_lands());
        assert!(target.is_some(), "the button reads Approve & land on {target:?}");
        click(cx, "tp-approve");
        cx.run_until_parked();
        assert_eq!(status_on_disk(&project, &made.key), TaskStatus::Done);
        assert!(project.path.join("repo/terms.md").is_file(), "merged into main");
        assert!(!made.dir.exists(), "tidied as Merge does");
        assert_eq!(shell.read_with(cx, |shell, _| shell.co.error.clone()), None);
    }

    /// The bug: where Approve lands, the page's files came from the task's folder against
    /// one merge base, not from the merge Approve lands. With two merge bases they differ: main
    /// already has b.md, and the merge adds only c.md.
    #[gpui::test]
    fn the_files_a_landing_approve_shows_are_the_merge_it_lands(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = code_root(true, "terms.md");
        let repo = project.path.join("repo");
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=Ren", "-c", "user.email=ren@kitsune.studio", "-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let a = git(&made.dir, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("b.md"), "# B\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "B"]);
        let b = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["merge", "-q", "--no-ff", "-m", "Main takes A", &a]);
        git(&made.dir, &["merge", "-q", "--no-ff", "-m", "Branch takes B", &b]);
        std::fs::write(made.dir.join("c.md"), "# C\n").unwrap();
        git(&made.dir, &["add", "-A"]);
        git(&made.dir, &["commit", "-qm", "C"]);
        let (shell, cx) = open_page(cx, &root, &made.key);
        let (seen, files) = shell.read_with(cx, |shell, _| {
            let data = shell.tp.data.as_ref().unwrap();
            (data.seen.clone(), data.files.clone())
        });
        let paths: Vec<String> = files.unwrap_or_default().into_iter().map(|(path, ..)| path).collect();
        assert_eq!(paths, ["c.md"], "the merge's own changes");
        let task = task::get(&project, &[], &made.key).unwrap();
        let (bound, shown) = loomfox_core::land::seen_with_diff(&project, &task);
        assert_eq!(seen, bound);
        assert_eq!(shown.unwrap().into_iter().map(|file| file.path).collect::<Vec<_>>(), paths, "exactly the list Approve is bound to");
    }

    #[gpui::test]
    fn when_it_cannot_land_the_task_stays_in_review_and_the_page_says_why(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = code_root(true, "README.md");
        let (shell, cx) = open_page(cx, &root, &made.key);
        click(cx, "tp-approve");
        cx.run_until_parked();
        assert_eq!(status_on_disk(&project, &made.key), TaskStatus::Review, "nothing marked done");
        let error = shell.read_with(cx, |shell, _| shell.co.error.clone()).unwrap_or_default();
        assert!(error.contains("didn't land on main") && error.contains("README.md"), "{error}");
        assert!(made.dir.is_dir(), "its folder and branch stay for Merge or a pull request");
        assert!(shown(cx, "tp-approve"), "approve again once it's fixed");
    }

    #[gpui::test]
    fn work_added_after_the_page_was_read_is_not_landed(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = code_root(true, "terms.md");
        let (shell, cx) = open_page(cx, &root, &made.key);
        // The bot commits more after you looked: approving what you saw must not land it.
        std::fs::write(made.dir.join("later.md"), "unseen\n").unwrap();
        for args in [&["add", "-A"][..], &["-c", "user.name=Ren", "-c", "user.email=ren@kitsune.studio", "-c", "commit.gpgsign=false", "commit", "-qm", "Later"][..]] {
            assert!(std::process::Command::new("git").arg("-C").arg(&made.dir).args(args).status().unwrap().success());
        }
        click(cx, "tp-approve");
        cx.run_until_parked();
        assert_eq!(status_on_disk(&project, &made.key), TaskStatus::Review);
        let error = shell.read_with(cx, |shell, _| shell.co.error.clone()).unwrap_or_default();
        assert!(error.contains("changed after you looked"), "{error}");
        assert!(!project.path.join("repo/terms.md").exists(), "main untouched");
    }

    #[gpui::test]
    fn with_land_on_main_off_approve_is_unchanged(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = code_root(false, "terms.md");
        let (shell, cx) = open_page(cx, &root, &made.key);
        assert_eq!(shell.read_with(cx, |shell, _| shell.shown_task_lands()), None, "the button reads Approve & mark done");
        click(cx, "tp-approve");
        assert_eq!(status_on_disk(&project, &made.key), TaskStatus::Done);
        assert!(!project.path.join("repo/terms.md").exists(), "nothing merged: Merge does that");
        assert!(made.dir.is_dir());
    }

    #[gpui::test]
    fn the_header_condenses_once_the_title_scrolls_away_and_its_title_scrolls_back(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = page_root(TaskStatus::Review);
        let long = (1..=80).map(|n| format!("- Item {n} of the checklist")).collect::<Vec<_>>().join("\n");
        let made = task::edit(&project, &made, None, Some(&long), None, GOD).unwrap();
        let (shell, cx) = open_page(cx, &root, &made.key);
        assert!(shown(cx, "tp-crumb") && !shown(cx, "tp-strip"), "a task opens at its brief");
        shell.update(cx, |shell, cx| {
            let data = shell.tp.data.as_ref().unwrap();
            let handle = shell.tp.scrolls.borrow().get(&shell.tp_slot(data)).unwrap().handle.clone();
            handle.set_offset(point(px(0.0), px(-600.0)));
            cx.notify();
        });
        assert!(shown(cx, "tp-strip") && !shown(cx, "tp-crumb"), "scrolled past the title: the strip with id, title and status");
        click(cx, "tp-strip-title");
        assert!(shown(cx, "tp-crumb"), "its title scrolls back to the brief");
    }

    /// The bug: the project folder on a task page ("calc / CLC-5", and "calc" under the title)
    /// couldn't be clicked. Both open the project's page.
    #[gpui::test]
    fn the_project_folder_on_a_task_opens_the_project(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = page_root(TaskStatus::Doing);
        let (shell, cx) = open_page(cx, &root, &made.key);
        for name in ["tp-crumb-project", "tp-meta-project"] {
            click(cx, name);
            assert_eq!(shell.read_with(cx, |shell, _| shell.co.page.clone()), crate::shell::templates::companies::Page::Project(project.id.clone()), "{name}");
            let key = made.key.clone();
            let id = project.id.clone();
            shell.update_in(cx, |shell, window, cx| shell.open_task_page(&id, &key, window, cx));
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn doing_has_no_action_in_the_header(cx: &mut TestAppContext) {
        let (_dir, root, _project, made) = page_root(TaskStatus::Doing);
        let (_shell, cx) = open_page(cx, &root, &made.key);
        assert!(shown(cx, "tp-brief-title") && shown(cx, "tp-meta"), "the page is drawn");
        assert!(!shown(cx, "tp-approve") && !shown(cx, "tp-reopen"), "nothing greyed out while it is being done");
        assert!(!shown(cx, "tp-delivered"), "nothing delivered yet");
    }

    #[gpui::test]
    fn a_sessions_row_opens_its_conversation_on_the_page_and_keeps_each_draft(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = page_root(TaskStatus::Review);
        let now = loomfox_core::time::now_secs();
        ended_run(&project, 1, "nadia", "claude", &made.key, "6b1f0c2e-4d7a-4f3e-9a51-0c9d2e7a1b44", now - 900);
        ended_run(&project, 2, "theo", "codex", &made.key, "0199a0c1-7e2b-7c41-b0de-3f6a9c2d5e81", now - 600);
        let (shell, cx) = open_page(cx, &root, &made.key);
        assert!(shown(cx, "tp-session-0") && shown(cx, "tp-session-1"));
        assert!(!shown(cx, "tp-switcher"), "two sessions: no switcher");
        assert!(shown(cx, "tp-picked-up"), "the assignee's chat starts with who picked it up");

        // A draft in Nadia's chat, then Theo's session: the page stays, only the chat part changes.
        shell.update(cx, |shell, cx| shell.tp.reply.update(cx, |input, cx| input.prefill("for Nadia", cx)));
        click(cx, "tp-session-1");
        assert!(shell.read_with(cx, |shell, _| shell.tp.target.is_some() && shell.tp.session.is_some()), "still the task page, Theo's session open");
        assert!(shown(cx, "tp-session-line") && shown(cx, "tp-session-back") && shown(cx, "tp-brief-title"));
        assert_eq!(shell.read_with(cx, |shell, cx| shell.tp.reply.read(cx).text()), "", "Theo's session has its own draft");
        assert_eq!(shell.read_with(cx, |shell, cx| shell.tp.reply.read(cx).placeholder_text()), "Message Theo: resumes this session");
        assert!(shown(cx, "tp-approve"), "Approve doesn't change in a session view");
        // Theo's session ran on Codex: its box offers Codex, never the bot's other agent.
        assert!(shown(cx, "tp-model-mark-codex") && !shown(cx, "tp-model-mark-claude"), "a Codex session's model pill is Codex's");

        // Back to Nadia's chat: her draft is where it was.
        click(cx, "tp-session-back");
        assert!(shell.read_with(cx, |shell, _| shell.tp.session.is_none()));
        assert_eq!(shell.read_with(cx, |shell, cx| shell.tp.reply.read(cx).text()), "for Nadia");
        assert!(!shown(cx, "tp-model-mark-codex"), "Nadia's chat uses her own pickers");
    }

    #[gpui::test]
    fn three_sessions_get_a_switcher_with_the_main_chat_first(cx: &mut TestAppContext) {
        let (_dir, root, project, made) = page_root(TaskStatus::Doing);
        let now = loomfox_core::time::now_secs();
        ended_run(&project, 1, "nadia", "claude", &made.key, "6b1f0c2e-4d7a-4f3e-9a51-0c9d2e7a1b44", now - 900);
        ended_run(&project, 2, "theo", "codex", &made.key, "0199a0c1-7e2b-7c41-b0de-3f6a9c2d5e81", now - 600);
        ended_run(&project, 3, "mira", "claude", &made.key, "9c2e7a1b-0c9d-4d7a-4f3e-6b1f0c2e9a51", now - 300);
        let (shell, cx) = open_page(cx, &root, &made.key);
        assert!(shown(cx, "tp-switcher") && shown(cx, "tp-switch-0") && shown(cx, "tp-switch-2"));
        assert!(shown(cx, "tp-session-line"), "with the switcher the main chat names its session too");
        assert!(!shown(cx, "tp-session-back"), "the switcher replaces Back");
        click(cx, "tp-switch-2");
        assert!(shell.read_with(cx, |shell, _| shell.tp.session.as_ref().is_some_and(|key| key.fox == "mira")));
        click(cx, "tp-switch-0");
        assert!(shell.read_with(cx, |shell, _| shell.tp.session.is_none()), "the first segment is the main chat");
    }

    #[test]
    fn the_delivered_card_reads_only_what_the_report_says() {
        assert_eq!(delivered(None), Delivered::default());
        assert_eq!(delivered(Some("  ")), Delivered::default());
        let report = "# OPN-2: PR-readiness checklist\n\n13 items from the last 20 merged outside PRs.\nReviewers asked most for tests.\n\n- [x] Checked against 20 merged PRs\n- [x] Markdown lint clean\n- [ ] Not done\n\nMore below.";
        let read = delivered(Some(report));
        assert_eq!(read.title.as_deref(), Some("OPN-2: PR-readiness checklist"));
        assert_eq!(read.summary.as_deref(), Some("13 items from the last 20 merged outside PRs. Reviewers asked most for tests."));
        assert_eq!(read.checks, ["Checked against 20 merged PRs", "Markdown lint clean"]);
        let plain = delivered(Some("Ranked the issues.\n```\n- [x] not a check\n```"));
        assert_eq!((plain.title, plain.summary.as_deref(), plain.checks.len()), (None, Some("Ranked the issues."), 0));
    }

    #[test]
    fn dates_read_short() {
        let now = 1_765_000_000;
        assert!(!day_time(now - 60, now).contains(','), "today: just the time");
        let older = now - 3 * 86_400;
        assert!(day_time(older, now).contains(", "));
        assert!(day_dot_time(older, now).contains(" · "));
        assert_eq!(day_only(now - 60, now), "today");
    }
}
