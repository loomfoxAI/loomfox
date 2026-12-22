//! Discovery: a new company's first plan, before anyone but its lead (the CEO) is hired. Your
//! brief, the lead's answer, its problem statement (Goal, In scope, Out of scope, Done looks
//! like), the team it proposes and the first project, with Edit, Approve team and a reply box.
//! Nothing here is made up: a part with no data is left out or says so.

use gpui::{AnyElement, App, Context, Div, Entity, Focusable, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_core::problem::{PARTS, Problem};

use crate::data::CompanyView;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::fox_badge;
use crate::shell::organisms::workflow_chat::role_label;
use crate::shell::pages::onboarding::{pill_button, probed};
use crate::shell::templates::companies::{Page, error_line, page_scroll, quiet};
use crate::shell::Shell;
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::TextInput;

/// The problem statement card's label column.
const LABEL_W: f32 = 120.0;

/// The First project card's line: "weekly-video · channels: #a, #b · workflow: Script → QA",
/// leaving out what doesn't exist.
pub(in crate::shell) fn first_project_line(project: Option<&str>, channels: &[String], steps: &[String]) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(project.map(str::to_string));
    if !channels.is_empty() {
        parts.push(format!("channels: {}", channels.iter().map(|name| format!("#{name}")).collect::<Vec<_>>().join(", ")));
    }
    if !steps.is_empty() {
        parts.push(format!("workflow: {}", steps.join(" → ")));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// What Approve team does: approve the waiting hires, the draft statement, both, or nothing.
pub(in crate::shell) fn approve_label(hires: usize, draft: bool) -> Option<&'static str> {
    (hires > 0 || draft).then_some("Approve team")
}

impl Shell {
    /// Whether Discovery is listed in the sidebar: the company has a lead and its plan is still
    /// open (a draft statement, hires waiting, a kickoff running, or no one else hired yet).
    pub(in crate::shell) fn discovery_shown(&self, company: &CompanyView) -> bool {
        let Some((_, ceo)) = self.ceo() else { return false };
        if self.co.page == Page::Discovery {
            return true;
        }
        let draft = loomfox_core::problem::read(&company.path).is_some_and(|problem| !problem.approved);
        let others = company.profiles.iter().any(|fox| fox.id != ceo.id && !fox.pending);
        draft || !self.ceo_proposal(company).is_empty() || self.kickoff.as_ref().is_some_and(|kick| kick.company == company.path) || !others
    }

    pub(in crate::shell) fn discovery_page(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, ceo)) = self.ceo() else {
            return page_scroll("discovery-scroll", div().child(quiet("Discovery needs a bot to lead it. Hire one from Bots.", theme)));
        };
        let problem = loomfox_core::problem::read(&company.path);
        let proposal = self.ceo_proposal(company);
        let kickoff = self.kickoff.as_ref().filter(|kick| kick.company == company.path && proposal.is_empty());
        let draft = problem.as_ref().is_some_and(|problem| !problem.approved);
        let editing = self.discovery_inputs(company).is_some();
        let lead = ceo.name.clone();

        let actions = if editing {
            div()
                .flex()
                .gap_2()
                .child(probed(
                    "discovery-cancel",
                    Button::new("discovery-cancel", "Cancel").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| {
                        this.co.discovery_edit = None;
                        cx.notify();
                    })),
                ))
                .child(probed("discovery-save", pill_button("discovery-save", "Save".into(), false, cx.listener(|this, _, _, cx| this.save_problem(cx)))))
        } else {
            div()
                .flex()
                .gap_2()
                .child(probed(
                    "discovery-edit",
                    Button::new("discovery-edit", "Edit").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(|this, _, window, cx| this.edit_problem(window, cx))),
                ))
                .children(approve_label(proposal.len(), draft).map(|label| {
                    probed("discovery-approve", pill_button("discovery-approve", label.into(), false, cx.listener(|this, _, _, cx| this.approve_team(cx))))
                }))
        };
        let header = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .px(px(crate::shell::templates::companies::PAGE_X))
            .py_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.0))
                    .flex()
                    .items_baseline()
                    .gap_3()
                    .child(self.company_crumbs(company, "Discovery".into(), theme, cx))
                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(format!("Your first project · lead: {lead}"))),
            )
            .child(actions);

        // The conversation: what you asked, then the lead's answer.
        let yours = self.ceo_brief().or_else(|| company.home.goals.iter().find(|goal| !goal.done).map(|goal| goal.title.clone()));
        let says = match () {
            _ if kickoff.is_some_and(|kick| kick.error.is_some()) => {
                format!("I couldn’t draft the plan: {}", kickoff.and_then(|kick| kick.error.clone()).unwrap_or_default())
            },
            _ if kickoff.is_some() => "I’m drafting the problem statement and the team. Nothing runs until you approve.".to_string(),
            _ if draft || !proposal.is_empty() => "Here is the problem statement and the team I’d start with. Edit anything before you approve.".to_string(),
            _ if problem.is_some() => "You approved the plan.".to_string(),
            _ if yours.is_some() => "Thanks. I’ll come back with a plan and the people we need.".to_string(),
            _ => "What are we building? Tell me in a sentence or two, and I’ll come back with a plan and the people we need.".to_string(),
        };
        let message = |who: String, portrait: Option<&std::path::PathBuf>, text: String, probe: &'static str| {
            probed(
                probe,
                div()
                    .w_full()
                    .flex()
                    .gap_3()
                    .child(fox_badge(&who, portrait, 28.0))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_0p5().child(div().font_weight(FontWeight::SEMIBOLD).child(who)).child(div().child(text))),
            )
        };
        let mut talk: Vec<AnyElement> = Vec::new();
        if let Some(yours) = yours {
            talk.push(message("You".into(), None, yours, "discovery-you"));
        }
        talk.push(message(lead.clone(), ceo.portrait.as_ref(), says, "discovery-lead"));
        if kickoff.is_some_and(|kick| kick.error.is_some()) {
            talk.push(
                div()
                    .pl(px(40.0))
                    .child(probed(
                        "discovery-retry",
                        Button::new("discovery-retry", "Try again").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(|this, _, window, cx| this.start_kickoff(window, cx))),
                    ))
                    .into_any_element(),
            );
        }

        let statement = self.problem_statement_card(company, problem.as_ref(), &lead, theme, cx);
        let team = self.proposed_team_card(company, &ceo.id, &proposal, theme, cx);
        let first = self.discovery_project_card(company, theme);
        let reply = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(probed("discovery-reply", self.onboarding.brief.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().text_sm().text_color(theme.muted_foreground).child(format!("Reply to {lead}. Nobody is hired until you approve.")))
                    .child(probed(
                        "discovery-send",
                        pill_button("discovery-send", format!("Send to {lead}"), false, cx.listener(|this, _, window, cx| this.reply_to_ceo(window, cx))),
                    )),
            );

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(page_scroll(
                "discovery-scroll",
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .children(talk)
                    .children(self.co.error.clone().map(|error| error_line(error, theme)))
                    // One column, as on the board: the statement, then the team.
                    .child(statement)
                    .child(team)
                    .children(first)
                    .child(reply),
            ))
            .into_any_element()
    }

    fn problem_statement_card(&self, company: &CompanyView, problem: Option<&Problem>, lead: &str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        // The statement's state in the shared badge: Done's shape once approved, Idle's while a draft.
        let badge = problem.map(|problem| {
            let (glyph, word) = if problem.approved { (Glyph::Done, "approved") } else { (Glyph::Idle, "draft") };
            probed("discovery-status", div().child(crate::shell::molecules::task_state::glyph_badge(glyph, word, "discovery-status", theme, cx)))
        });
        let row = |ix: usize, value: AnyElement| {
            probed(
                format!("discovery-part-{ix}"),
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(div().flex_none().w(px(LABEL_W)).pt(px(2.0)).text_sm().text_color(theme.muted_foreground).child(PARTS[ix]))
                    .child(div().flex_1().min_w_0().child(value)),
            )
        };
        let mut body: Vec<AnyElement> = Vec::new();
        match (self.discovery_inputs(company), problem) {
            (Some(inputs), _) => {
                for (ix, input) in inputs.iter().enumerate() {
                    body.push(row(ix, input.clone().into_any_element()));
                }
            },
            (None, Some(problem)) => {
                for (ix, part) in problem.parts().into_iter().enumerate().filter(|(_, part)| !part.is_empty()) {
                    body.push(row(ix, div().text_sm().child(part.to_string()).into_any_element()));
                }
            },
            (None, None) => body.push(quiet(&format!("{lead} hasn’t written one yet. Edit to write it yourself."), theme)),
        }
        if problem.is_some() || self.discovery_inputs(company).is_some() {
            body.push(
                div()
                    .pt_1()
                    .flex()
                    .child(div().px_2().py(px(2.0)).rounded(px(4.0)).border_1().border_color(theme.border).text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(loomfox_core::problem::FILE))
                    .into_any_element(),
            );
        }
        card(div().child(heading("Problem statement")).children(badge.map(|badge| div().ml_auto().child(badge))), body, theme)
    }

    /// The hires the lead proposed, waiting on you; once approved, who reports to the lead.
    fn proposed_team_card(
        &self,
        company: &CompanyView,
        ceo: &str,
        proposal: &[(&loomfox_core::approval::Approval, Option<&crate::data::FoxView>)],
        theme: &Theme,
        cx: &App,
    ) -> Div {
        let row = |ix: usize, name: String, role: String, portrait: Option<&std::path::PathBuf>, tag: &'static str| {
            probed(
                format!("discovery-team-{ix}"),
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(fox_badge(&name, portrait, 22.0))
                    // Name, role and its tag on one line.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(name))
                            .when(!role.is_empty(), |this| this.child(div().min_w_0().truncate().text_sm().text_color(theme.muted_foreground).child(role)))
                            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(tag)),
                    ),
            )
        };
        let mut body: Vec<AnyElement> = proposal
            .iter()
            .enumerate()
            .map(|(ix, (item, fox))| {
                let (name, role) = match (fox, &item.hire) {
                    (Some(fox), _) => (fox.name.clone(), role_label(fox.role.as_deref().unwrap_or_default())),
                    (None, Some(hire)) => (hire.name.clone(), role_label(&hire.role)),
                    (None, None) => (item.title.clone(), String::new()),
                };
                row(ix, name, role, fox.and_then(|fox| fox.portrait.as_ref()), "new")
            })
            .collect();
        if body.is_empty() {
            body = company
                .profiles
                .iter()
                .filter(|fox| fox.reports_to == ceo && !fox.pending)
                .enumerate()
                .map(|(ix, fox)| row(ix, fox.name.clone(), role_label(fox.role.as_deref().unwrap_or_default()), fox.portrait.as_ref(), "hired"))
                .collect();
        }
        if body.is_empty() && self.drafting_ceo(&company.path).is_some() {
            // The lead is drafting the team: a turning ring and a line, and where the hires come.
            let name = company.profile(ceo).map(|fox| fox.name.clone()).unwrap_or_else(|| ceo.to_string());
            body.push(probed(
                "discovery-drafting",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 14.0, "discovery-drafting", theme, cx))
                    .child(t!("disc.drafting_team", name = name).into_owned()),
            ));
            body.push(crate::shell::atoms::waiting::placeholder("discovery-team", &[(1.0, 38.0), (1.0, 38.0), (1.0, 38.0)], 8.0, cx));
        }
        if body.is_empty() {
            body.push(quiet("No one is proposed yet.", theme));
        }
        let needs = (!proposal.is_empty()).then(|| {
            probed(
                "discovery-needs",
                div().ml_auto().child(crate::shell::molecules::task_state::glyph_badge(
                    crate::shell::atoms::glyphs::Glyph::NeedsYou,
                    crate::shell::atoms::glyphs::Glyph::NeedsYou.label(),
                    "discovery-needs",
                    theme,
                    cx,
                )),
            )
        });
        card(div().child(heading("Proposed team")).children(needs), body, theme)
    }

    /// The first shown project, its channels (and the goal's channel) and its workflow's steps.
    fn discovery_project_card(&self, company: &CompanyView, theme: &Theme) -> Option<AnyElement> {
        let project = company.projects.iter().find(|project| !project.hidden);
        let mut channels: Vec<String> = company
            .channels
            .iter()
            .filter(|channel| project.is_some_and(|project| channel.project.as_deref() == Some(project.id.as_str())))
            .map(|channel| channel.name.clone())
            .collect();
        if let Some(first) = loomfox_core::company_new::first_channel(&company.path).filter(|first| !channels.contains(first)) {
            channels.push(first);
        }
        let workflow = company
            .workflows
            .iter()
            .find(|flow| project.is_some_and(|project| flow.works_in.project.as_deref() == Some(project.id.as_str())))
            .or_else(|| company.workflows.first());
        let steps: Vec<String> = workflow.map(|flow| flow.steps.iter().map(|step| step.title.clone()).collect()).unwrap_or_default();
        let line = first_project_line(project.map(|project| project.name.as_str()), &channels, &steps)?;
        Some(
            probed(
                "discovery-first-project",
                card(heading("First project"), vec![div().text_sm().text_color(theme.muted_foreground).child(line).into_any_element()], theme),
            )
            .into_any_element(),
        )
    }

    /// Edit: the four parts in boxes, filled from the statement there is.
    fn edit_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let problem = loomfox_core::problem::read(&company.path).unwrap_or_default();
        let inputs: Vec<Entity<TextInput>> = problem
            .parts()
            .into_iter()
            .map(|part| {
                let part = part.to_string();
                cx.new(|cx| {
                    let mut input = TextInput::new(cx).multi_line(2);
                    input.prefill(part, cx);
                    input
                })
            })
            .collect();
        if let Some(first) = inputs.first() {
            first.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
        }
        self.co.discovery_edit = Some((company.path.clone(), inputs));
        cx.notify();
    }

    /// The open Edit's inputs, when it was opened on `company`.
    fn discovery_inputs(&self, company: &CompanyView) -> Option<&Vec<Entity<TextInput>>> {
        self.co.discovery_edit.as_ref().filter(|(path, _)| *path == company.path).map(|(_, inputs)| inputs)
    }

    /// Save: writes the statement as a draft by the lead (an approved one goes back to draft).
    fn save_problem(&mut self, cx: &mut Context<Self>) {
        let Some((path, inputs)) = self.co.discovery_edit.clone() else { return };
        let Some((company, ceo)) = self.ceo() else { return };
        if company.path != path {
            return;
        }
        let mut problem = Problem { lead: ceo.id.clone(), ..Problem::default() };
        for (ix, input) in inputs.iter().enumerate() {
            problem.set_part(ix, &input.read(cx).text());
        }
        match loomfox_core::problem::write(&path, &problem) {
            Ok(()) => {
                self.co.discovery_edit = None;
                self.co.error = None;
            },
            Err(error) => self.co.error = Some(error),
        }
        cx.notify();
    }

    /// Approve team: approves each hire the lead proposed, then the statement.
    fn approve_team(&mut self, cx: &mut Context<Self>) {
        if !self.co.nyd.decisions.ready(crate::shell::pages::approval_detail::now_ms()) {
            return;
        }
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let hires: Vec<u32> = self.ceo_proposal(company).iter().map(|(item, _)| item.n).collect();
        for n in hires {
            self.decide_step(n, loomfox_core::approval::Status::Approved, None, cx);
            if self.co.error.is_some() {
                return;
            }
        }
        if let Err(error) = loomfox_core::problem::approve(&path) {
            self.co.error = Some(error);
        }
        cx.notify();
    }
}

fn heading(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

fn card(title: Div, body: Vec<AnyElement>, theme: &Theme) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .px_4()
        .py_3()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(brand::panel_raised())
        .child(title.flex().items_center().gap_2().pb_1())
        .children(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_project_line_leaves_out_what_is_missing() {
        let channels = vec!["episode-15".to_string(), "thumbnails".to_string()];
        let steps = vec!["Script".to_string(), "QA".to_string(), "You approve".to_string()];
        assert_eq!(
            first_project_line(Some("weekly-video"), &channels, &steps).as_deref(),
            Some("weekly-video · channels: #episode-15, #thumbnails · workflow: Script → QA → You approve")
        );
        assert_eq!(first_project_line(None, &channels[..1], &[]).as_deref(), Some("channels: #episode-15"));
        assert_eq!(first_project_line(None, &[], &[]), None);
    }

    #[test]
    fn approve_team_shows_only_with_something_to_approve() {
        assert_eq!(approve_label(0, false), None);
        assert_eq!(approve_label(2, false), Some("Approve team"));
        assert_eq!(approve_label(0, true), Some("Approve team"));
    }
}
