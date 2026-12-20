//! Guided empty states. A company's setup is two steps, shown as Home's slim setup line: hire a
//! worker, then give it a first task. The order follows Paperclip's first-run (name the company,
//! create the first agent, then hand it work); the progress comes from the company's own state,
//! and hiding the line is remembered per company, as in Orca's setup checklist. Code mode's "Add a
//! project" and "Create your first task" follow Orca's empty main area. See
//! THIRD_PARTY_NOTICES.md.

use gpui::{
    AnyElement, App, Context, Div, FontWeight, Window, div, prelude::*, px,
};

use crate::shell::atoms::illustrations::Art;
use crate::shell::pages::onboarding::probed;
use crate::shell::Shell;
use crate::tokens::brand;
use crate::data::{CompanyView, FoxView};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// How far a company is through setup: its first worker (not a pending hire), and whether any
/// worker has a task.
pub(in crate::shell) struct Progress<'a> {
    pub worker: Option<&'a FoxView>,
    pub tasked: bool,
}

impl Progress<'_> {
    pub const STEPS: usize = 2;

    pub fn of(company: &CompanyView) -> Progress<'_> {
        Progress {
            worker: company.profiles.iter().find(|fox| !fox.pending),
            tasked: company.rows.iter().any(|row| row.task.is_some() && row.fox.is_some()),
        }
    }

    pub fn done(&self) -> usize {
        usize::from(self.worker.is_some()) + usize::from(self.tasked)
    }
}

/// An empty page's guided state: the small illustration, a headline, one line, one action.
pub(in crate::shell) fn guided_empty(art_size: f32, headline: &str, line: &str, action: AnyElement, theme: &Theme, cx: &App) -> Div {
    div()
        .w_full()
        .py_8()
        .flex()
        .flex_col()
        .items_center()
        .gap_4()
        .child(crate::shell::atoms::illustrations::panel(Art::Empty, art_size, art_size * 2.0 / 3.0, None, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(headline.to_string()))
                .child(div().max_w(px(420.0)).text_center().text_sm().text_color(theme.muted_foreground).child(line.to_string())),
        )
        .child(action)
}

impl Shell {
    /// An empty page with no workers yet: its guided state, with Hire a worker.
    pub(in crate::shell) fn hire_line(
        &self,
        place: &str,
        headline: &str,
        line: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = format!("{place}-hire");
        let hire = probed(
            id.clone(),
            Button::new(gpui::SharedString::from(id), "Hire bot")
                .on_click(cx.listener(|this, _, window, cx| this.open_new_fox(window, cx))),
        );
        guided_empty(240.0, headline, line, hire, theme, cx).into_any_element()
    }
}

// Code mode.
impl Shell {
    /// A company with no projects: the add-project menu's three actions as tiles.
    pub(in crate::shell) fn add_first_project(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        type Pick = fn(&mut Shell, &mut Window, &mut Context<Shell>);
        let tiles: [(&'static str, &'static [u8], &'static str, &'static str, Pick); 3] = [
            ("first-project-browse", crate::tokens::icons::FOLDER_OPEN, "Browse folder", "Any folder on this Mac, with or without git.", |this, window, cx| {
                this.browse_for_project(window, cx)
            }),
            ("first-project-clone", crate::tokens::icons::GLOBE, "Clone from URL", "Paste a git link and Loomfox copies it here.", |this, window, cx| {
                this.open_clone_project(window, cx)
            }),
            ("first-project-new", crate::tokens::icons::PLUS, "Create new project", "An empty project in your Loomfox folder.", |this, window, cx| {
                this.open_new_project(window, cx)
            }),
        ];
        let tiles = tiles.into_iter().map(|(id, glyph, title, line, pick)| {
            probed(
                id,
                div()
                    .id(id)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .cursor_pointer()
                    .hover(|style| style.border_color(theme.ring))
                    .on_click(cx.listener(move |this, _, window, cx| pick(this, window, cx)))
                    .child(
                        div()
                            .flex_none()
                            .size(px(36.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.0))
                            .bg(theme.accent)
                            .child(crate::tokens::icons::icon(glyph).size(px(18.0)).text_color(theme.foreground)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().font_weight(FontWeight::MEDIUM).child(title))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(line)),
                    ),
            )
        });
        div().flex_1().min_h_0().flex().items_center().justify_center().bg(theme.background).child(
            div()
                .id("first-project")
                .w(px(460.0))
                .flex()
                .flex_col()
                .items_center()
                .gap_6()
                .child(crate::shell::atoms::illustrations::panel(Art::Empty, 220.0, 220.0, None, cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1()
                        .child(div().text_size(px(22.0)).font_weight(FontWeight::SEMIBOLD).child("Open your first project"))
                        .child(div().text_color(theme.muted_foreground).child("Agents run in tabs right next to your code.")),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .on_children_prepainted(|bounds, _, _| crate::probe::record_all("first-project-tile-", &bounds))
                        .children(tiles),
                ),
        )
    }

}

impl Shell {
    /// The hires the CEO asked for that wait on you, each with its worker.
    pub(in crate::shell) fn ceo_proposal<'a>(
        &self,
        company: &'a CompanyView,
    ) -> Vec<(&'a loomfox_core::approval::Approval, Option<&'a FoxView>)> {
        let Some((_, ceo)) = self.ceo() else { return Vec::new() };
        let now = loomfox_core::time::now_secs();
        let mut items: Vec<_> = company
            .home
            .approvals
            .iter()
            .filter(|item| {
                item.kind == loomfox_core::approval::Kind::Hire && item.waiting(now) && item.requested_by == ceo.id
            })
            .map(|item| {
                let fox = item.hire.as_ref().and_then(|hire| company.profiles.iter().find(|fox| fox.id == hire.fox));
                (item, fox)
            })
            .collect();
        items.sort_by_key(|(item, _)| item.n);
        items
    }

    /// The CEO's card on Home, while it has no team: asking what to build, holding the brief, or
    /// proposing hires. None without a CEO, or once the company has other workers.
    pub(in crate::shell) fn ceo_card(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, ceo) = self.ceo()?;
        let proposal = self.ceo_proposal(company);
        let others = company.profiles.iter().any(|fox| fox.id != ceo.id && !fox.pending);
        if others && proposal.is_empty() {
            return None;
        }
        let first = self.projects.state.profile.name.split_whitespace().next().map(str::to_string);
        let brief = self.ceo_brief();
        let kickoff = self.kickoff.as_ref().filter(|kick| kick.company == company.path && proposal.is_empty());
        let says = match (&brief, proposal.is_empty()) {
            _ if kickoff.is_some_and(|kick| kick.error.is_some()) => {
                format!("I couldn’t draft your first tasks: {}", kickoff.and_then(|kick| kick.error.clone()).unwrap_or_default())
            },
            _ if kickoff.is_some() => {
                "I’m drafting your first tasks and the people we need. Nothing runs until you approve.".to_string()
            },
            (_, false) => format!(
                "I read your brief. Here’s who I’d start with: {}. Tick the ones you want and I’ll get them going.",
                plural_people(proposal.len())
            ),
            (Some(_), true) => "Thanks. I’ll come back with a plan and the people we need.".to_string(),
            (None, true) => format!(
                "Hi{}. What are we building? Tell me in a sentence or two, and I’ll come back with a plan and the people we need.",
                first.map(|first| format!(" {first}")).unwrap_or_default()
            ),
        };
        let message = div()
            .flex()
            .gap_3()
            .child(crate::shell::molecules::foxes::fox_avatar(&ceo.name, ceo.portrait.as_ref(), 40.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(ceo.name.clone()))
                            .child(div().text_xs().text_color(brand::apricot()).child(crate::shell::organisms::workflow_chat::role_label(ceo.role.as_deref().unwrap_or_default()))),
                    )
                    .child(div().text_color(theme.foreground).child(says)),
            );
        let retry = kickoff.filter(|kick| kick.error.is_some()).map(|_| {
            div().child(probed(
                "home-kickoff-retry",
                Button::new("home-kickoff-retry", "Try again")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(|this, _, window, cx| this.start_kickoff(window, cx))),
            ))
        });
        let drafting = kickoff.is_some_and(|kick| kick.error.is_none()).then(|| probed("home-kickoff", div().text_xs().text_color(theme.muted_foreground).child("Drafting…")));
        let reply_open = kickoff.is_none() && (brief.is_none() || self.co.ceo_reply);
        let send_label = format!("Send to {}", ceo.name);
        let reply = reply_open.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("Reply to {}", ceo.name)),
                )
                .child(probed("home-ceo-reply", self.onboarding.brief.clone()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div().text_sm().text_color(theme.muted_foreground).child("Nobody is hired until you approve."),
                        )
                        .child(probed(
                            "home-ceo-send",
                            crate::shell::pages::onboarding::pill_button(
                                "home-ceo-send",
                                send_label.clone(),
                                false,
                                cx.listener(|this, _, window, cx| this.reply_to_ceo(window, cx)),
                            ),
                        )),
                )
        });
        let brief_block = (brief.is_some() && proposal.is_empty() && !self.co.ceo_reply && kickoff.is_none()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .pl_3()
                .border_l_2()
                .border_color(theme.border)
                .child(div().text_xs().text_color(theme.muted_foreground).child(format!("Your brief is with {}", ceo.name)))
                .child(div().text_sm().child(brief.clone().unwrap_or_default()))
                .child(div().ml(px(-8.0)).child(probed(
                    "home-ceo-edit",
                    Button::new("home-ceo-edit", "Edit")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Xs)
                        .on_click(cx.listener(|this, _, _, cx| this.edit_ceo_brief(cx))),
                )))
        });
        let hires = (!proposal.is_empty()).then(|| {
            let rows = proposal.iter().map(|(item, fox)| {
                let n = item.n;
                let on = !self.co.ceo_off.contains(&n);
                let (name, role) = match (fox, &item.hire) {
                    (Some(fox), _) => (fox.name.clone(), crate::shell::organisms::workflow_chat::role_label(fox.role.as_deref().unwrap_or_default())),
                    (None, Some(hire)) => (hire.name.clone(), crate::shell::organisms::workflow_chat::role_label(&hire.role)),
                    (None, None) => (item.title.clone(), String::new()),
                };
                let face = crate::shell::molecules::foxes::fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 32.0);
                div()
                    .id(("home-ceo-hire", n as usize))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.accent))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.co.ceo_off.remove(&n) {
                            this.co.ceo_off.insert(n);
                        }
                        cx.notify();
                    }))
                    .child(crate::ui::checkbox::Checkbox::new(("home-ceo-hire-check", n as usize), on))
                    .child(face)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().font_weight(FontWeight::MEDIUM).child(name))
                                    .child(div().text_xs().text_color(theme.muted_foreground).child(role)),
                            )
                            .child(div().truncate().text_sm().text_color(theme.muted_foreground).child(item.summary.clone())),
                    )
                    .into_any_element()
            });
            let rows: Vec<AnyElement> = rows.collect();
            let chosen = proposal.iter().filter(|(item, _)| !self.co.ceo_off.contains(&item.n)).count();
            let approve = match chosen {
                0 => None,
                1 => Some("Approve 1 hire".to_string()),
                n => Some(format!("Approve {n} hires")),
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .on_children_prepainted(|bounds, _, _| crate::probe::record_all("home-ceo-hire-", &bounds))
                .children(rows)
                .child(
                    div()
                        .pt_2()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .when(!self.co.ceo_reply, |this| {
                            this.child(probed(
                                "home-ceo-reply-open",
                                Button::new("home-ceo-reply-open", format!("Reply to {}", ceo.name))
                                    .variant(ButtonVariant::Ghost)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.co.ceo_reply = true;
                                        cx.notify();
                                    })),
                            ))
                        })
                        .children(approve.map(|label| {
                            probed(
                                "home-ceo-approve",
                                crate::shell::pages::onboarding::pill_button(
                                    "home-ceo-approve",
                                    label,
                                    false,
                                    cx.listener(|this, _, _, cx| this.approve_ceo_hires(cx)),
                                ),
                            )
                        })),
                )
        });
        Some(
            div()
                .id("home-ceo")
                .max_w(px(720.0))
                .flex()
                .flex_col()
                .gap_4()
                .p_5()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .child(message)
                .children(drafting)
                .children(retry)
                .children(brief_block)
                .children(hires)
                .children(reply)
                .into_any_element(),
        )
    }

    /// Send on Home: the reply becomes the CEO's brief (added to it once there is one).
    pub(in crate::shell) fn reply_to_ceo(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = self.onboarding.brief.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let earlier = if self.co.ceo_reply { None } else { self.ceo_brief() };
        if let Some(earlier) = earlier.filter(|earlier| !text.contains(earlier.as_str())) {
            let both = format!("{earlier}\n\n{text}");
            self.onboarding.brief.update(cx, |input, cx| input.prefill(both, cx));
        }
        if self.send_brief(cx) {
            self.onboarding.brief.update(cx, |input, cx| input.prefill("", cx));
            self.co.ceo_reply = false;
            self.co.error = None;
        } else {
            self.co.error = self.onboarding.message.take().map(|(_, error)| error);
        }
        cx.notify();
    }

    /// Edit on Home: the brief back in the reply box.
    pub(in crate::shell) fn edit_ceo_brief(&mut self, cx: &mut Context<Self>) {
        let brief = self.ceo_brief().unwrap_or_default();
        self.onboarding.brief.update(cx, |input, cx| input.prefill(brief, cx));
        self.co.ceo_reply = true;
        cx.notify();
    }

    /// "Approve N hires": approves each ticked one; the others stay waiting in Needs you.
    fn approve_ceo_hires(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let chosen: Vec<u32> = self
            .ceo_proposal(company)
            .iter()
            .map(|(item, _)| item.n)
            .filter(|n| !self.co.ceo_off.contains(n))
            .collect();
        // One press, several decisions: checked once, then each step unpaced.
        if !self.co.nyd.decisions.ready(crate::shell::pages::approval_detail::now_ms()) {
            return;
        }
        for n in chosen {
            self.decide_step(n, loomfox_core::approval::Status::Approved, None, cx);
            if self.co.error.is_some() {
                break;
            }
        }
        self.co.ceo_off.clear();
    }
}

/// "one person", "three people".
fn plural_people(count: usize) -> String {
    const WORDS: [&str; 10] = ["no one", "one person", "two people", "three", "four", "five", "six", "seven", "eight", "nine"];
    match count {
        0..=2 => WORDS[count].to_string(),
        3..=9 => format!("{} people", WORDS[count]),
        n => format!("{n} people"),
    }
}

#[cfg(test)]
mod tests {
    use super::Progress;
    use crate::data::{CompanyView, FoxView, TaskRow, WorktreeRow};

    #[test]
    fn setup_progress_follows_the_company() {
        let mut company = CompanyView::default();
        assert_eq!((Progress::of(&company).worker.is_none(), Progress::of(&company).done()), (true, 0));
        // A hire waiting for approval isn't a worker yet.
        company.profiles.push(FoxView { id: "reed".into(), pending: true, ..FoxView::default() });
        assert_eq!(Progress::of(&company).done(), 0);
        company.profiles[0].pending = false;
        assert_eq!(Progress::of(&company).done(), 1);
        let task = TaskRow {
            key: "1".into(),
            n: Some(1),
            id: None,
            goal: None,
            parent: None,
            deps: Vec::new(),
            blocked: None,
            title: "Build the weekly revenue report".into(),
            body: String::new(),
            status: Default::default(),
            agent: None,
            base: None,
            branch: None,
            ahead: None,
            legacy: false,
            updated: String::new(),
            pr: None,
            merges_on_github: false,
            merged: None,
            archived: false,
            labels: Vec::new(),
        };
        company.rows.push(WorktreeRow {
            project: 0,
            kind: loomfox_core::WorktreeKind::Linked,
            fox: Some("reed".into()),
            label: String::new(),
            path: Default::default(),
            exists: true,
            task: Some(task),
        });
        assert!(Progress::of(&company).tasked);
        assert_eq!(Progress::of(&company).done(), Progress::STEPS);
    }
}

// Home with a CEO: its message and your reply, then the team it proposes.
