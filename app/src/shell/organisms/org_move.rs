//! Moving a bot on the org chart: which cards a dragged bot may drop on, the panel that says
//! what a move changes while the bot is held, the line under the chart, and after the drop the
//! Undo toast and the bot's reporting line and history.

use gpui::{AnyElement, Context, Div, FontWeight, HighlightStyle, SharedString, StyledText, div, prelude::*, px};
use loomfox_core::activity::{Event, verb};
use loomfox_core::fox::GOD;
use loomfox_core::workflow::Who;

use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::organisms::org_side::{PANEL_W, action_pill, live_tasks};
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::org_chart::{hex, line_color, org_face, reports_up_to};
use crate::tokens::brand;
use crate::tokens::theme::Theme;

/// How long Undo stays after a move.
pub(in crate::shell) const UNDO_SECS: u64 = 10;

/// The last change of manager made on the chart, while it can be undone.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct OrgUndo {
    pub id: String,
    /// The manager before and after, worker ids or [`GOD`].
    pub from: String,
    pub to: String,
    /// When it moved (Unix seconds).
    pub at: u64,
    /// Seconds left to undo it.
    pub left: u64,
    /// Which move this is, so an older move's countdown can't close a newer one's toast.
    pub generation: u64,
    /// The bot's reporting-line history, newest first, read when it moved.
    pub history: Vec<Event>,
}

/// Who a bot reports to, [`GOD`] for you.
pub(in crate::shell) fn manager_of(fox: &FoxView) -> &str {
    if fox.reports_to.is_empty() { GOD } else { fox.reports_to.as_str() }
}

/// Whether bot `id` can be dropped on `to` ([`GOD`]: You) to report to it: not on itself, its
/// own manager, anyone under it, or a bot waiting for approval or blocked.
pub(in crate::shell) fn drop_target(company: &CompanyView, id: &str, to: &str) -> bool {
    let Some(fox) = company.profile(id) else { return false };
    if fox.pending || to == id || manager_of(fox) == to {
        return false;
    }
    if to == GOD {
        return true;
    }
    company.profile(to).is_some_and(|other| !other.pending && other.blocked.is_none() && !reports_up_to(&company.profiles, to, id))
}

/// A manager's name as a sentence says it: a bot's name, or "you".
fn manager_name(company: &CompanyView, id: &str) -> String {
    if id == GOD || id.is_empty() { "you".to_string() } else { company.fox_name(id) }
}

/// The history lines for a bot: "You moved Wren from Piper to Ash", "You hired Wren", from its
/// activity, newest first, each with when ("05:24" today, else "Dec 3").
pub(in crate::shell) fn history_lines(company: &CompanyView, fox: &FoxView, events: &[Event], now: u64) -> Vec<(String, String)> {
    let today = loomfox_core::time::local(now).date;
    let who = |by: &str| if by == GOD || by.is_empty() { "You".to_string() } else { company.fox_name(by) };
    events
        .iter()
        .filter(|event| event.fox.as_deref() == Some(fox.id.as_str()))
        .filter_map(|event| {
            let text = match event.verb.as_str() {
                verb::REPORTS_TO => {
                    let (from, to) = event.detail.as_deref()?.split_once('>')?;
                    format!("{} moved {} from {} to {}", who(&event.by), fox.name, manager_name(company, from), manager_name(company, to))
                },
                verb::HIRED => format!("{} hired {}", who(&event.by), fox.name),
                _ => return None,
            };
            let at = loomfox_core::time::parse_rfc3339(&event.ts)?;
            let local = loomfox_core::time::local(at);
            let when = if local.date == today { local.hm } else { short_date(&local.date) };
            Some((when, text))
        })
        .collect()
}

/// "2026-12-03" → "Dec 3".
fn short_date(date: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut parts = date.split('-').skip(1);
    match (parts.next().and_then(|m| m.parse::<usize>().ok()), parts.next().and_then(|d| d.parse::<u32>().ok())) {
        (Some(month @ 1..=12), Some(day)) => format!("{} {day}", MONTHS[month - 1]),
        _ => date.to_string(),
    }
}

/// The workflows that have a step for `id` and a step for `manager`: a move leaves `manager`
/// on those steps until the workflow is edited.
pub(in crate::shell) fn workflows_naming<'a>(company: &'a CompanyView, id: &str, manager: &str) -> Vec<&'a loomfox_core::workflow::Workflow> {
    let names = |workflow: &loomfox_core::workflow::Workflow, who: &str| {
        workflow.steps.iter().any(|step| matches!(&step.who, Who::Worker { id } if id == who))
    };
    if manager == GOD {
        return Vec::new();
    }
    company.workflows.iter().filter(|workflow| names(workflow, id) && names(workflow, manager)).collect()
}

/// Text with some parts in bold chalk: `parts` are (text, bold).
fn rich(parts: &[(&str, bool)]) -> StyledText {
    let bold = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(hex(0xf6f5f4)), ..Default::default() };
    let mut text = String::new();
    let mut highlights = Vec::new();
    for (part, strong) in parts {
        let start = text.len();
        text.push_str(part);
        if *strong {
            highlights.push((start..text.len(), bold));
        }
    }
    StyledText::new(SharedString::from(text)).with_highlights(highlights)
}

/// A bullet line in the move panel.
fn bullet(mark: &'static str, mark_color: gpui::Hsla, parts: &[(&str, bool)], theme: &Theme) -> Div {
    div()
        .flex()
        .gap(px(9.0))
        .text_size(px(13.0))
        .line_height(px(19.0))
        .text_color(theme.muted_foreground)
        .child(div().flex_none().w(px(10.0)).text_color(mark_color).child(mark))
        .child(div().flex_1().min_w_0().child(rich(parts)))
}

/// A panel heading: "What changes", "History".
fn heading(text: impl Into<SharedString>) -> Div {
    div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(text.into())
}

fn rule() -> Div {
    div().h(px(1.0)).my(px(2.0)).bg(line_color())
}

impl Shell {
    /// A manager's face, `size` across: a bot's, or yours.
    fn manager_face(&self, company: &CompanyView, id: &str, size: f32, theme: &Theme) -> AnyElement {
        match company.profile(id) {
            Some(fox) if id != GOD => org_face(fox, size),
            _ => self.user_avatar(size, theme),
        }
    }

    /// A box in the reporting line: a face, a name and an optional note under it.
    fn line_box(&self, company: &CompanyView, id: &str, note: Option<String>, to: bool, theme: &Theme) -> Div {
        let name = if id == GOD { "You".to_string() } else { company.fox_name(id) };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(9.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(if to { brand::fox_orange() } else { line_color() })
            .when(to, |this| this.bg(hex(0x1f1610)))
            .when(!to && note.is_some(), |this| this.opacity(0.6))
            .child(self.manager_face(company, id, 22.0, theme))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(0xf6f5f4)).child(name))
                    .children(note.map(|note| div().truncate().text_size(px(11.5)).text_color(theme.muted_foreground).child(note))),
            )
    }

    /// "Piper → Ash".
    fn line_row(&self, from: Div, to: Div) -> Div {
        div().flex().items_center().gap(px(8.0)).child(from).child(div().flex_none().text_color(hex(0x8e8d91)).child("→")).child(to)
    }

    /// The panel while a bot is held over the chart: what dropping it changes, and where it can go.
    pub(in crate::shell) fn org_move_panel(&self, company: &CompanyView, fox: &FoxView, over: Option<&str>, theme: &Theme) -> AnyElement {
        let name = fox.name.as_str();
        let from = manager_of(fox).to_string();
        let from_name = manager_name(company, &from);
        let target = over.filter(|to| drop_target(company, &fox.id, to));
        let role = fox.role.as_deref().filter(|role| !role.is_empty()).map(crate::shell::organisms::workflow_chat::role_label);
        let sub = match role {
            Some(role) => format!("{role} · drag onto a bot to change who {name} reports to"),
            None => format!("Drag onto a bot to change who {name} reports to"),
        };
        let to_box = match target {
            Some(to) => self.line_box(company, to, None, true, theme),
            None => div()
                .flex_1()
                .min_w_0()
                .px(px(10.0))
                .py(px(9.0))
                .rounded(px(10.0))
                .border_1()
                .border_dashed()
                .border_color(hex(0x4a4a4e))
                .text_size(px(13.0))
                .text_color(theme.muted_foreground)
                .child("Drop on a bot"),
        };
        let to_name = target.map(|to| manager_name(company, to));
        let live = live_tasks(fox, company).len();
        let mut changes: Vec<Div> = Vec::new();
        let manager = match &to_name {
            Some(to) if to == "you" => format!("{name} reports straight to you"),
            Some(to) => format!("{to} is {name}’s manager"),
            None => format!("The bot you drop on becomes {name}’s manager"),
        };
        let rest = format!(" from now on, instead of {from_name}.");
        changes.push(bullet("•", hex(0x6b6a70), &[(&manager, true), (&rest, false)], theme));
        let stay = match live {
            0 => "Nothing restarts.".to_string(),
            1 => format!("{name}’s live task stays with {name}."),
            n => format!("{name}’s {n} live tasks stay with {name}."),
        };
        changes.push(bullet("•", hex(0x6b6a70), &[(&stay, true), (if live == 0 { "" } else { " Nothing restarts." }, false)], theme));
        for workflow in workflows_naming(company, &fox.id, &from) {
            let rest = format!(" names {from_name} on a step. It keeps {from_name} there until you edit the workflow.");
            changes.push(bullet("•", hex(0x6b6a70), &[(&workflow.name, true), (&rest, false)], theme));
        }
        let reports: Vec<String> = company.profiles.iter().filter(|other| other.reports_to == fox.id).map(|other| other.name.clone()).collect();
        if !reports.is_empty() {
            let who = crate::shell::templates::companies::and_list(&reports);
            let rest = format!(" still report to {name} and move with {name}.");
            changes.push(bullet("•", hex(0x6b6a70), &[(&who, true), (&rest, false)], theme));
        }
        changes.push(bullet("•", hex(0x6b6a70), &[("Budget, skills and connectors don’t change.", false)], theme));
        let own = format!(" to report straight to you. Not under {name}’s own reports.");
        let wheres = [
            bullet("•", hex(0x6b6a70), &[("Any bot, or ", false), ("You", true), (&own, false)], theme),
            bullet(
                "•",
                hex(0x6b6a70),
                &[("After you drop: ", false), ("Undo", true), (" for 10 seconds. The same move is in the bot’s ⋯ menu as ", false), ("Reports to…", true), (", for the keyboard.", false)],
                theme,
            ),
        ];
        probed(
            "org-move-panel",
            div()
                .id("org-move-panel")
                .flex_none()
                .w(px(PANEL_W))
                .h_full()
                .overflow_y_scroll()
                .border_l_1()
                .border_color(line_color())
                .p(px(crate::shell::templates::companies::PANEL_PAD))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(crate::shell::molecules::foxes::fox_avatar(name, fox.portrait.as_ref(), 44.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(format!("Move {name}")))
                                .child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(sub)),
                        ),
                )
                .child(self.line_row(self.line_box(company, &from, None, false, theme), to_box))
                .child(rule())
                .child(heading("What changes"))
                .children(changes)
                .child(heading(format!("Where {name} can go")).mt(px(4.0)))
                .children(wheres),
        )
    }

    /// Under the panel's header after a move: the reporting line before and after, what it
    /// changed, and the bot's history.
    pub(in crate::shell) fn org_moved_body(&self, company: &CompanyView, fox: &FoxView, undo: &OrgUndo, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let now = loomfox_core::time::now_secs();
        let since = loomfox_core::time::local(undo.at).hm;
        let (name, to_name) = (fox.name.clone(), manager_name(company, &undo.to));
        let from_name = manager_name(company, &undo.from);
        let check = |text: String| bullet("✓", hex(0xaaa9ad), &[(&text, false)], theme).text_color(hex(0xf6f5f4));
        let mut lines: Vec<AnyElement> = vec![
            check(if to_name == "you" { format!("{name} reports straight to you now.") } else { format!("{to_name} is {name}’s manager now.") }).into_any_element(),
            check(match live_tasks(fox, company).len() {
                0 => "Nothing restarted.".to_string(),
                1 => format!("{name}’s live task stayed with {name}."),
                n => format!("{name}’s {n} live tasks stayed with {name}."),
            })
            .into_any_element(),
        ];
        for (ix, workflow) in workflows_naming(company, &fox.id, &undo.from).into_iter().enumerate() {
            let shown = workflow.clone();
            let edit = div()
                .id(("org-moved-edit", ix))
                .ml(px(6.0))
                .text_color(brand::apricot())
                .cursor_pointer()
                .hover(|this| this.text_color(brand::fox_orange()))
                .child("Edit workflow")
                .on_click(cx.listener(move |this, _, window, cx| this.wf_open(shown.clone(), window, cx)));
            lines.push(
                div()
                    .flex()
                    .gap(px(9.0))
                    .text_size(px(13.0))
                    .line_height(px(19.0))
                    .text_color(hex(0xf6f5f4))
                    .child(div().flex_none().w(px(10.0)).text_color(brand::fox_orange()).child("!"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .child(format!("{} still names {from_name} on a step.", workflow.name))
                            .child(probed(format!("org-moved-edit-{ix}"), edit)),
                    )
                    .into_any_element(),
            );
        }
        let history = history_lines(company, fox, &undo.history, now);
        let mut out = vec![
            heading("Reporting line").into_any_element(),
            self.line_row(
                self.line_box(company, &undo.from, Some("until just now".into()), false, theme),
                self.line_box(company, &undo.to, Some(format!("since {since}")), true, theme),
            )
            .into_any_element(),
            div().flex().flex_col().gap(px(8.0)).children(lines).into_any_element(),
        ];
        if !history.is_empty() {
            out.push(rule().into_any_element());
            out.push(heading("History").into_any_element());
            out.push(
                probed(
                    "org-history",
                    div().flex().flex_col().gap(px(7.0)).text_size(px(13.0)).children(history.into_iter().map(|(when, text)| {
                        div()
                            .flex()
                            .gap(px(6.0))
                            .child(div().flex_none().text_color(theme.muted_foreground).child(when))
                            .child(div().flex_none().text_color(hex(0x6b6a70)).child("·"))
                            .child(div().min_w_0().text_color(hex(0xf6f5f4)).child(text))
                    })),
                ),
            );
        }
        out
    }

    /// Under the chart while a bot is held: whom it will report to, Release to move, esc cancels.
    pub(in crate::shell) fn org_move_hint(&self, company: &CompanyView, fox: &FoxView, over: Option<&str>, theme: &Theme) -> AnyElement {
        let name = fox.name.as_str();
        let from = manager_name(company, manager_of(fox));
        let kbd = |key: &'static str| {
            div()
                .px(px(6.0))
                .rounded(px(5.0))
                .border_1()
                .border_color(hex(0x3a3a3d))
                .text_size(px(11.5))
                .text_color(theme.muted_foreground)
                .child(key)
        };
        let (text, release) = match over.filter(|to| drop_target(company, &fox.id, to)) {
            Some(to) => {
                let to = manager_name(company, to);
                let to = if to == "you" { "you".to_string() } else { to };
                (rich(&[(name, true), (" will report to ", false), (&to, true), (&format!(" instead of {from}."), false)]), true)
            },
            None => (rich(&[("Drag ", false), (name, true), (" onto a bot, or You, to change who it reports to.", false)]), false),
        };
        probed(
            "org-move-hint",
            div()
                .w_full()
                .mt(px(18.0))
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(line_color())
                .bg(hex(0x101011))
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(hex(0xf6f5f4))
                .child(div().flex_1().min_w_0().child(text))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(px(12.5))
                        .text_color(theme.muted_foreground)
                        .when(release, |this| this.child("Release to move"))
                        .child(div().flex().items_center().gap(px(6.0)).child(kbd("esc")).child("cancels")),
                ),
        )
    }

    /// "Wren now reports to Ash · Undo · ⌘Z · 10 s", over the bottom of the page.
    pub(in crate::shell) fn org_undo_toast(&self, company: &CompanyView, undo: &OrgUndo, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let fox = company.profile(&undo.id)?;
        let to = if undo.to == GOD { "you".to_string() } else { company.fox_name(&undo.to) };
        let cream = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(brand::cream()), ..Default::default() };
        let text = format!("{} now reports to {to}", fox.name);
        let highlights = vec![(0..fox.name.len(), cream), (text.len() - to.len()..text.len(), cream)];
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(22.0))
                .flex()
                .justify_center()
                .child(probed(
                    "org-undo-toast",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .pl(px(16.0))
                        .pr(px(12.0))
                        .py(px(10.0))
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(hex(0x3a3a3d))
                        .bg(hex(0x1b1b1e))
                        .shadow_lg()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hex(0xf6f5f4))
                        .whitespace_nowrap()
                        .child(org_face(fox, 22.0))
                        .child(StyledText::new(SharedString::from(text)).with_highlights(highlights))
                        .child(probed(
                            "org-undo",
                            action_pill("org-undo", "Undo", false).ml(px(6.0)).on_click(cx.listener(|this, _, _, cx| this.undo_move(cx))),
                        ))
                        .child(div().text_size(px(12.0)).text_color(theme.muted_foreground).child(format!("⌘Z · {} s", undo.left))),
                ))
                .into_any_element(),
        )
    }

    /// Bot `id` now reports to `to`: written at once, with Undo for [`UNDO_SECS`] and the bot
    /// selected. A line that would come back round is refused.
    pub(in crate::shell) fn move_manager(&mut self, id: &str, to: &str, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.co.org_drag = None;
        let Some(company) = self.current_company() else { return };
        let Some(fox) = company.profile(id) else { return };
        let from = manager_of(fox).to_string();
        if from == to {
            return;
        }
        if let Some(refusal) = crate::shell::pages::org_chart::loop_refusal(company, id, to) {
            self.co.error = Some(refusal);
            cx.notify();
            return;
        }
        let path = company.path.clone();
        if let Err(error) = loomfox_core::fox::set_reports_to(&path, id, to) {
            self.co.error = Some(error);
            cx.notify();
            return;
        }
        self.co.error = None;
        self.co.org_selected = Some(id.to_string());
        self.co.org_answer = None;
        self.co.org_notice = None;
        self.co.org_undo_gen += 1;
        let generation = self.co.org_undo_gen;
        let history: Vec<Event> = loomfox_core::activity::recent(&path, 500)
            .into_iter()
            .filter(|event| event.fox.as_deref() == Some(id) && matches!(event.verb.as_str(), verb::REPORTS_TO | verb::HIRED))
            .collect();
        let at = loomfox_core::time::now_secs();
        self.co.org_undo = Some(OrgUndo { id: id.to_string(), from, to: to.to_string(), at, left: UNDO_SECS, generation, history });
        // ⌘Z reaches the page while Undo shows.
        if let Some(focus) = self.co.org_focus.clone() {
            window.focus(&focus, cx);
        }
        cx.spawn(async move |this, cx| {
            for _ in 0..UNDO_SECS {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let going = this
                    .update(cx, |this, cx| match this.co.org_undo.as_mut() {
                        Some(undo) if undo.generation == generation => {
                            undo.left = undo.left.saturating_sub(1);
                            if undo.left == 0 {
                                this.co.org_undo = None;
                            }
                            cx.notify();
                            true
                        },
                        _ => false,
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
        self.reload(cx);
        cx.notify();
    }

    /// Puts the last move back: the bot reports to its old manager again.
    pub(in crate::shell) fn undo_move(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.co.org_undo.take() else { return };
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        self.co.error = loomfox_core::fox::set_reports_to(&path, &undo.id, &undo.from).err();
        self.reload(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use loomfox_core::activity::{Event, verb};
    use loomfox_core::fox::GOD;
    use loomfox_core::workflow::{Step, Who, Workflow};

    use super::{drop_target, history_lines, workflows_naming};
    use crate::data::{CompanyView, FoxView};

    fn fox(id: &str, reports_to: &str) -> FoxView {
        let mut name = id.to_string();
        name[..1].make_ascii_uppercase();
        FoxView { id: id.into(), name, reports_to: reports_to.into(), ..FoxView::default() }
    }

    fn studio() -> CompanyView {
        let mut pending = fox("yuki", "ash");
        pending.pending = true;
        CompanyView {
            profiles: vec![fox("reed", GOD), fox("ash", "reed"), fox("piper", "reed"), fox("wren", "piper"), fox("scout", "piper"), fox("kit", "wren"), pending],
            ..CompanyView::default()
        }
    }

    #[test]
    fn a_bot_drops_on_any_bot_or_you_but_not_its_manager_itself_or_those_under_it() {
        let company = studio();
        assert!(drop_target(&company, "wren", "ash"));
        assert!(drop_target(&company, "wren", GOD), "straight to you");
        assert!(drop_target(&company, "wren", "scout"), "a peer");
        assert!(!drop_target(&company, "wren", "piper"), "already its manager");
        assert!(!drop_target(&company, "wren", "wren"), "itself");
        assert!(!drop_target(&company, "wren", "kit"), "its own report");
        assert!(!drop_target(&company, "wren", "yuki"), "a hire waiting for approval");
        assert!(!drop_target(&company, "reed", GOD), "already reports to you");
        assert!(!drop_target(&company, "yuki", "reed"), "a waiting hire doesn't move");
    }

    #[test]
    fn history_says_who_moved_or_hired_the_bot_and_when() {
        let company = studio();
        let wren = company.profile("wren").unwrap();
        let now = loomfox_core::time::parse_rfc3339("2026-12-12T05:30:00Z").unwrap();
        let event = |ts: &str, verb: &str, detail: &str| Event {
            ts: ts.into(),
            by: GOD.into(),
            verb: verb.into(),
            fox: Some("wren".into()),
            detail: Some(detail.into()),
            ..Event::default()
        };
        let events = vec![
            event("2026-12-12T05:24:00Z", verb::REPORTS_TO, "piper>ash"),
            event("2026-12-12T05:20:00Z", verb::REPORTS_TO, "ash>GOD"),
            event("2026-12-03T10:00:00Z", verb::HIRED, "Wren"),
            Event { fox: Some("ash".into()), ..event("2026-12-03T10:00:00Z", verb::HIRED, "Ash") },
        ];
        let lines = history_lines(&company, wren, &events, now);
        let texts: Vec<&str> = lines.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(texts, ["You moved Wren from Piper to Ash", "You moved Wren from Ash to you", "You hired Wren"]);
        assert_eq!(lines[0].0, loomfox_core::time::local(now - 6 * 60).hm, "today: the time");
        assert_eq!(lines[2].0, "Dec 3", "another day: the date");
    }

    #[test]
    fn a_workflow_with_steps_for_the_bot_and_its_old_manager_is_named() {
        let mut company = studio();
        let step = |id: &str| Step { title: id.into(), rule: String::new(), who: Who::Worker { id: id.into() } };
        company.workflows = vec![
            Workflow { id: "weekly".into(), name: "Weekly episode".into(), steps: vec![step("piper"), step("wren")], ..Workflow::default() },
            Workflow { id: "other".into(), name: "Other".into(), steps: vec![step("wren")], ..Workflow::default() },
        ];
        let named: Vec<&str> = workflows_naming(&company, "wren", "piper").iter().map(|workflow| workflow.name.as_str()).collect();
        assert_eq!(named, ["Weekly episode"]);
        assert!(workflows_naming(&company, "wren", GOD).is_empty());
    }
}
