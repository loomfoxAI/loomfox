//! The task page's brief: what was asked and what came back, on top of one scroll with the
//! conversation after it. Title (the page's only large type), one meta line (status, who asked,
//! project, goal), the description as rendered markdown, the live line while its bot works, the
//! delivered result while it is in review or done (its summary, its pull request, branch and
//! files as rows, the checks it ran), then sub-tasks. A hairline and "Nadia picked up OPN-2"
//! start the chat. Once the title scrolls under the header, the header condenses to a strip
//! with the title and status; clicking the title scrolls back up. Everything shown is what the
//! task has: a row with nothing to say is left out.

use gpui::{AnimationExt, AnyElement, Context, FontWeight, ScrollHandle, SharedString, div, point, prelude::*, px, relative};
use loomfox_core::activity::verb;
use loomfox_core::fox::GOD;
use loomfox_core::task::TaskStatus;
use loomfox_core::task_state::TaskState;

use crate::data::{CompanyView, RunView, TaskRow};
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::fox_avatar;
use crate::shell::molecules::task_state::state_badge;
use crate::shell::organisms::ai::task_sessions::SWITCHER_FROM;
use crate::shell::organisms::home_work::row_state;
use crate::shell::organisms::selectable_text;
use crate::shell::pages::approval_detail::clock;
use crate::shell::pages::onboarding::{probed, probed_shrink};
use crate::shell::pages::task_page::{TaskPageData, TaskScroll, ghost_pill};
use crate::shell::templates::companies::quiet;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, EXTERNAL_LINK, FILE, FOLDER, GIT_BRANCH, GIT_PULL_REQUEST, ROTATE_CCW, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// The scroll's top padding above the title.
const BRIEF_TOP: f32 = 26.0;
/// How many changed files the delivered card lists before "+N more files".
const FILES_SHOWN: usize = 4;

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
        _ => "today".into(),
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
            TaskScroll { handle, rows }
        });
        if scroll.rows != rows {
            scroll.rows = rows;
            let scrolled = -f32::from(scroll.handle.offset().y);
            let max = f32::from(scroll.handle.max_offset().y);
            if crate::shell::molecules::chat_scroll::follows(scrolled, max, newest_yours) {
                scroll.handle.scroll_to_bottom();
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
    pub(in crate::shell) fn task_header_lead(&self, company: &CompanyView, data: &TaskPageData, state: &TaskState, condensed: bool, mono: &SharedString, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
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
                    .child(icon(FOLDER).size(px(14.0)).text_color(gpui::rgb(0x8E8D91)))
                    .child(div().min_w_0().truncate().child(project))
                    .child(div().flex_none().text_color(gpui::rgb(0x3A3A3D)).child("/"))
                    .child(div().flex_none().font_family(mono.clone()).text_size(px(12.5)).text_color(gpui::rgb(0xAAA9AD)).child(id)),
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
            .child(div().flex_none().font_family(mono.clone()).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(gpui::rgb(0xAAA9AD)).child(id))
            .child(probed("tp-strip-title", title))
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
            TaskStatus::Review => Some(probed(
                "tp-approve",
                Button::new("tp-approve", "Approve & mark done")
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .height(px(30.0))
                    .padding_x(px(14.0))
                    .leading(icon(CHECK).size(px(14.0)))
                    .on_click(cx.listener(|this, _, _, cx| this.approve_review(cx))),
            )),
            TaskStatus::Done => Some(probed(
                "tp-reopen",
                Button::new("tp-reopen", "Reopen")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .leading(icon(ROTATE_CCW).size(px(14.0)))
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
            .child(self.task_subtasks(company, data, now, theme, cx))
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
                let who = if by == GOD { "you".to_string() } else { company.profile(by).map(|fox| fox.name.clone()).unwrap_or_else(|| by.to_string()) };
                Some(format!("Asked by {who} · {}", day_only(at, now)))
            },
            (None, Some(at)) => Some(format!("Asked {}", day_only(at, now))),
            _ => None,
        };
        let project = company.projects.iter().find(|project| project.id == data.project_id).map(|project| project.name.clone());
        let goal = task.goal.and_then(|n| company.home.goals.iter().find(|goal| goal.n == n)).map(|goal| format!("Goal: {}", goal.title));
        let mut parts: Vec<AnyElement> = Vec::new();
        parts.push(div().flex_none().child(state_badge(state, "tp-meta-state", theme, cx)).into_any_element());
        let mut first = true;
        for part in [
            asked.map(|asked| div().flex_none().child(asked).into_any_element()),
            project.map(|name| div().flex_none().flex().items_center().gap(px(5.0)).child(icon(FOLDER).size(px(13.0)).text_color(gpui::rgb(0x8E8D91))).child(name).into_any_element()),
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
        let name = run.fox.as_deref().map(|fox| company.profile(fox).map(|fox| fox.name.clone()).unwrap_or_else(|| fox.to_string())).unwrap_or_else(|| "Its bot".into());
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
                .child(div().flex_none().whitespace_nowrap().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(brand::working()).child(format!("{name} is working · {elapsed}")))
                .children(doing.map(|doing| div().min_w_0().truncate().text_size(px(13.0)).text_color(gpui::rgb(0xAAA9AD)).child(doing)))
                .child(div().flex_1())
                .child(probed(
                    "tp-jump-chat",
                    Button::new("tp-jump-chat", "Jump to chat").variant(ButtonVariant::Outline).size(ButtonSize::Xs).rounded_full().on_click(cx.listener(|this, _, _, cx| this.jump_to_chat(cx))),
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
        let mono = crate::tokens::fonts::mono(cx);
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
            let base = task.base.clone().unwrap_or_else(|| "its base".into());
            let ahead = data.ahead.map(|n| format!("{} · ahead of {base}", crate::shell::templates::companies::plural(n, "commit", "commits")));
            rows.push(probed(
                "tp-dv-branch",
                row("tp-dv-branch", GIT_BRANCH)
                    .child(div().min_w_0().truncate().font_family(mono.clone()).text_size(px(12.5)).child(branch.clone()))
                    .child(div().flex_1())
                    .children(ahead.map(|ahead| div().flex_none().font_weight(FontWeight::NORMAL).text_size(px(12.5)).text_color(gpui::rgb(0x8E8D91)).child(ahead))),
            ));
        }
        let files = data.files.clone().unwrap_or_default();
        for (ix, (path, added, removed)) in files.iter().take(FILES_SHOWN).enumerate() {
            let counts = div()
                .flex_none()
                .flex()
                .gap(px(8.0))
                .font_weight(FontWeight::NORMAL)
                .text_size(px(12.5))
                .when(*added > 0, |this| this.child(div().text_color(gpui::rgb(0x9FD8A8)).child(format!("+{added}"))))
                .when(*removed > 0, |this| this.child(div().text_color(gpui::rgb(0xF26D6D)).child(format!("−{removed}"))));
            rows.push(probed(
                format!("tp-dv-file-{ix}"),
                row(&format!("tp-dv-file-{ix}"), FILE).child(div().min_w_0().truncate().font_family(mono.clone()).text_size(px(12.5)).child(path.clone())).child(div().flex_1()).child(counts),
            ));
        }
        if files.len() > FILES_SHOWN {
            let more = files.len() - FILES_SHOWN;
            rows.push(row("tp-dv-more", FILE).text_color(gpui::rgb(0x8E8D91)).font_weight(FontWeight::NORMAL).child(crate::shell::templates::companies::plural(more, "more file", "more files")).into_any_element());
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
                .child(div().min_w_0().truncate().child(if name.is_some() { "sent this for your review" } else { "Sent for your review" }))
                .child(div().flex_1())
                .children(when.map(|when| div().flex_none().font_family(mono.clone()).text_size(px(11.5)).child(when)))
        };
        let title = report.title.clone().unwrap_or_else(|| format!("{id}: {}", task.title));
        let footer = (task.status == TaskStatus::Done).then(|| {
            let (who, at) = match done {
                Some(event) if event.by == GOD => ("Approved by you".to_string(), loomfox_core::time::parse_rfc3339(&event.ts)),
                Some(event) => (format!("Marked done by {}", company.profile(&event.by).map(|fox| fox.name.clone()).unwrap_or_else(|| event.by.clone())), loomfox_core::time::parse_rfc3339(&event.ts)),
                None => ("Marked done".to_string(), None),
            };
            let tail = match at {
                Some(at) => format!("· {} · {id} marked done", clock(at, now)),
                None => format!("· {id} marked done"),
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
    /// conversation and how it ended.
    pub(in crate::shell) fn task_chat_part(&self, company: &CompanyView, data: &TaskPageData, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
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
        match (&self.tp.session, open) {
            (Some(_), Some(session)) => {
                match &self.tp.session_data {
                    Some(shown) => {
                        let thread = self.task_thread(company, shown, now, theme, cx);
                        parts.push(selectable_text::area(&self.ch.select, "tp-session-chat", thread, cx));
                        parts.extend(self.session_end_row(shown, session, theme, cx));
                    },
                    None => parts.push(quiet("Loading the session…", theme)),
                }
            },
            (Some(_), None) => parts.push(quiet("This session isn’t on the task any more.", theme)),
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
                let thread = self.task_thread(company, main_only.as_ref().unwrap_or(data), now, theme, cx);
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
                .child(div().min_w_0().truncate().child(format!("picked up {id} · {}", day_time(started, now)))),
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
            div().text_size(px(12.5)).text_color(gpui::rgb(0x8E8D91)).child(format!("You approved {id} · {}", clock(at, now))),
        ))
    }

    /// The brief's sub-tasks.
    pub(in crate::shell) fn task_subtasks(&self, company: &CompanyView, data: &TaskPageData, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let task = &data.task;
        let mono: SharedString = crate::tokens::fonts::mono(cx);
        let children: Vec<&TaskRow> = company
            .task_rows()
            .filter_map(|row| row.task.as_ref())
            .filter(|child| task.id.is_some() && child.parent == task.id)
            .collect();
        let children_done = children.iter().filter(|child| child.status == TaskStatus::Done).count();
        let add_sub = probed(
            "tp-add-sub",
            ghost_pill(theme)
                .id("tp-add-sub")
                .cursor_pointer()
                .hover(|this| this.border_color(theme.ring))
                .child("+ Sub-task")
                .on_click(cx.listener(|this, _, window, cx| this.start_subtask(window, cx))),
        );
        let sub_rows = children.iter().enumerate().map(|(ix, child)| {
            let target = child.id.clone().unwrap_or_default();
            let child_state = row_state(company, child, now);
            let done = child.status == TaskStatus::Done;
            probed(
                format!("tp-sub-{ix}"),
                div()
                    .id(("tp-sub", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px(px(14.0))
                    .py(px(8.0))
                    .when(ix > 0, |this| this.border_t_1())
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .child(crate::shell::glyph_mark(Glyph::of(&child_state), 12.0, format!("tp-sub-mark-{ix}"), theme, cx))
                    .child(div().flex_none().text_xs().font_family(mono.clone()).text_color(gpui::rgb(0x6f6e72)).child(target.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.5))
                                    .when(done, |this| this.text_color(gpui::rgb(0x6f6e72)).line_through())
                                    .child(child.title.clone()),
                            )
                            .child(crate::shell::molecules::task_state::state_line(&child_state, None, format!("tp-sub-{ix}"), now, theme, cx)),
                    )
                    .when(!done, |this| this.child(state_badge(&child_state, format!("tp-sub-{ix}"), theme, cx)))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx))),
            )
        });
        let sub_input = self.tp.subtask.clone().map(|input| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px(px(14.0))
                .py_2()
                .when(!children.is_empty(), |this| this.border_t_1())
                .border_color(theme.border)
                .child(div().flex_1().child(probed("tp-sub-title", input)))
                .child(probed(
                    "tp-sub-add",
                    Button::new("tp-sub-add", "Add").size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| this.add_subtask(cx))),
                ))
        });
        let progress = (!children.is_empty()).then(|| {
            div().flex_1().max_w(px(120.0)).h(px(4.0)).rounded(px(4.0)).bg(gpui::rgb(0x232326)).child(
                div().h_full().w(relative(children_done as f32 / children.len() as f32)).rounded(px(4.0)).bg(theme.foreground),
            )
        });
        let has_rows = !children.is_empty() || self.tp.subtask.is_some();
        let subtasks = div()
            .flex()
            .flex_col()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .when(has_rows, |this| this.border_b_1().border_color(theme.border))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.0)).child("Sub-tasks"))
                    .when(!children.is_empty(), |this| {
                        this.child(
                            div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(format!(
                                "{children_done} of {}",
                                children.len()
                            )),
                        )
                    })
                    .children(progress)
                    .child(div().flex_1())
                    .child(add_sub),
            )
            .children(sub_rows)
            .children(sub_input)
            .when(!has_rows, |this| this.child(div().px(px(14.0)).pb_3().child(quiet("None yet.", theme))));
        subtasks.into_any_element()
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

        // Back to Nadia's chat: her draft is where it was.
        click(cx, "tp-session-back");
        assert!(shell.read_with(cx, |shell, _| shell.tp.session.is_none()));
        assert_eq!(shell.read_with(cx, |shell, cx| shell.tp.reply.read(cx).text()), "for Nadia");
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
