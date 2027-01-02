//! Companies mode's Home: the company's name and what it is building, a slim setup line while
//! setup isn't done, then two columns. On the left, Give someone a task (a sentence, a worker,
//! three ideas from the worker's role, Send) and the team; on the right, Needs you, Working now
//! and This month. An empty section says in one line what will show there. Once there is work
//! Home turns into the working view ([`crate::shell::organisms::home_work`]): the goal, Tasks, tiles, Needs you and
//! Recent activity.

use gpui::{AnyElement, Context, Div, Entity, Focusable, FontWeight, SharedString, Window, div, prelude::*, px, relative};
use loomfox_core::task::{self, NewTask};

use crate::shell::templates::companies::{
    Need, Page, WorkerState, dollars, error_line, heading, limit_usd, manager_name, month_name,
    page_scroll, quiet, worker_state,
};
use crate::shell::pages::onboarding::probed;
use crate::shell::organisms::setup_guide::Progress;
use crate::shell::Shell;
use crate::tokens::brand;
use crate::data::{CompanyView, FoxView};
use crate::tokens::icons::{CHEVRON_DOWN, NETWORK, PLUS, icon};
use crate::shell::organisms::terminal_view::Launch;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::Side;
use crate::ui::textarea::Textarea;

/// Home's Give someone a task.
pub(in crate::shell) struct HomeComposer {
    pub text: Entity<TextInput>,
    /// The worker it goes to, by id; None: the CEO, else the first worker.
    pub worker: Option<String>,
    pub worker_open: bool,
    /// The goal the task serves: None, the first open one; Some(None), no goal.
    pub goal: Option<Option<u32>>,
    pub goal_open: bool,
    pub busy: bool,
}

impl HomeComposer {
    pub fn new(cx: &mut gpui::App) -> Self {
        Self {
            // Bare: Home draws its one-line frame (it still grows as the text wraps).
            text: cx.new(|cx| Textarea::new(cx).placeholder(t!("home.task_placeholder")).bare()),
            worker: None,
            worker_open: false,
            goal: None,
            goal_open: false,
            busy: false,
        }
    }
}

/// Three things to ask a worker for, from its role.
pub(in crate::shell) fn ideas(role: &str) -> [std::borrow::Cow<'static, str>; 3] {
    let role = role.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| role.contains(word));
    if has(&["ceo", "chief", "founder", "manager", "lead"]) {
        [t!("home.idea_ceo_1"), t!("home.idea_ceo_2"), t!("home.idea_ceo_3")]
    } else if has(&["design"]) {
        [t!("home.idea_design_1"), t!("home.idea_design_2"), t!("home.idea_design_3")]
    } else if has(&["engineer", "developer", "backend", "frontend", "code", "coder", "programmer"]) {
        [t!("home.idea_eng_1"), t!("home.idea_eng_2"), t!("home.idea_eng_3")]
    } else if has(&["market", "social", "content", "writer", "copy", "growth"]) {
        [t!("home.idea_market_1"), t!("home.idea_market_2"), t!("home.idea_market_3")]
    } else if has(&["research", "analyst"]) {
        [t!("home.idea_research_1"), t!("home.idea_research_2"), t!("home.idea_research_3")]
    } else {
        [t!("home.idea_other_1"), t!("home.idea_other_2"), t!("home.idea_other_3")]
    }
}

/// A task's title from what was typed: its first line, cut at a word near 60 characters.
pub(in crate::shell) fn task_title(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    if line.chars().count() <= 60 {
        return line.trim_end_matches(['.', ' ']).to_string();
    }
    let cut: String = line.chars().take(60).collect();
    let cut = cut.rsplit_once(' ').map(|(head, _)| head.to_string()).unwrap_or(cut);
    format!("{}…", cut.trim_end_matches([',', '.', ' ']))
}

impl Shell {
    /// Home.
    pub(in crate::shell) fn company_home(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let home = &company.home;
        let proposed = self.ceo_proposal(company);
        // A new company's CEO drafting its first hires and tasks (or having failed to).
        let drafting = self.kickoff.as_ref().is_some_and(|kick| kick.company == company.path);
        let states: Vec<(&FoxView, WorkerState)> =
            company.profiles.iter().map(|fox| (fox, worker_state(fox, home))).collect();

        // Banners: a worker stopped at its budget (until you answer it), or paused.
        let banners: Vec<AnyElement> = states
            .iter()
            .filter(|(fox, state)| {
                matches!(state, WorkerState::OverBudget | WorkerState::Paused) && !fox.kept_paused
            })
            .enumerate()
            .map(|(ix, (fox, _))| self.pause_banner(ix, fox, theme, cx))
            .collect();

        let mut needs = self.all_needs(company, now, cx);
        needs.retain(|need| !matches!(need, Need::Approval(item) if proposed.iter().any(|(own, _)| own.n == item.n)));
        // A bot paused at its budget asks through its banner above; Needs you doesn't repeat it.
        needs.retain(|need| !matches!(need, Need::Budget(fox) if states.iter().any(|(shown, state)| {
            shown.id == fox.id && matches!(state, WorkerState::OverBudget | WorkerState::Paused) && !shown.kept_paused
        })));
        // The one "working" rule the sidebar and Bots use too.
        let working = company.profiles.iter().filter(|fox| crate::shell::templates::companies::bot_working(fox, company, now)).count();
        let has_work = working > 0 || home.doing + home.review > 0 || home.spend > 0.0 || !needs.is_empty();
        if has_work {
            let alerts = self.budget_alerts(&states, theme, cx);
            let right = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(self.work_tiles(company, &states, &needs, now, theme, cx))
                .child(self.needs_card(company, &needs, now, theme, cx))
                .child(self.activity_card(company, now, theme, cx));
            let left = div()
                .w(relative(0.6))
                .flex_none()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_4()
                .child(self.home_composer(company, theme, cx))
                .child(self.tasks_card(company, now, theme, cx));
            // Home's own scroll handle, so an answer box opened in Needs you can scroll into view.
            return crate::ui::scroll_area::ScrollArea::new("home-scroll").track_scroll(&self.rp.home_scroll).flex_1().min_h_0().child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(self.home_header(company, true, theme, cx))
                    .when_some(self.co.error.clone(), |this, error| this.child(error_line(error, theme)))
                    .children(self.brief_editor(theme, cx))
                    // The setup line is first-run only: a company with tasks is past it.
                    .when(!company.task_rows().any(|row| row.task.is_some()), |this| this.children(self.setup_line(company, theme, cx)))
                    .children(self.cleanup_offer(true, theme, cx))
                    .when(!proposed.is_empty() || drafting, |this| this.children(self.ceo_card(company, theme, cx)))
                    .children(banners)
                    .children(alerts)
                    .child(div().flex().items_start().gap(px(18.0)).child(left).child(right))
                    .px_8()
                    .py_6(),
            )
            .into_any_element();
        }

        let need_rows: Vec<AnyElement> = needs
            .iter()
            .take(6)
            .enumerate()
            .map(|(ix, need)| self.need_row("home", ix, company, need, now, theme, cx))
            .collect();
        let need_count = needs.len();
        let working_rows: Vec<AnyElement> = home
            .runs
            .iter()
            .filter(|run| !run.needs_you)
            .enumerate()
            .map(|(ix, run)| self.run_row(ix, company, run, now, theme, cx))
            .collect();

        let see_all = (need_count > 0).then(|| {
            probed(
                "home-see-all",
                Button::new("home-see-all", t!("home.see_all"))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::Inbox, cx))),
            )
        });
        let right = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_5()
            .child(section(
                heading(t!("co.needs_you"), None, see_all),
                need_rows,
                &t!("home.needs_empty"),
                theme,
            ))
            .child(section(
                heading(t!("home.working_now"), None, None),
                working_rows,
                &t!("home.working_empty"),
                theme,
            ))
            .child(self.this_month(company, theme, cx));
        let left = div()
            .w(relative(0.6))
            .flex_none()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.home_composer(company, theme, cx))
            .child(self.team_card(company, theme, cx));

        page_scroll(
            "home-scroll",
            div()
                .flex()
                .flex_col()
                .gap_5()
                .child(self.home_header(company, false, theme, cx))
                .when_some(self.co.error.clone(), |this, error| this.child(error_line(error, theme)))
                .children(self.brief_editor(theme, cx))
                .children(self.setup_line(company, theme, cx))
                .children(self.cleanup_offer(true, theme, cx))
                .when(!proposed.is_empty() || drafting, |this| this.children(self.ceo_card(company, theme, cx)))
                .children(banners)
                .child(div().flex().items_start().gap_5().child(left).child(right)),
        )
    }

    /// The company's name, "Building: {brief}" with Edit brief, and Org chart and Hire.
    fn home_header(&self, company: &CompanyView, work: bool, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let goal = if work { self.goal_line(company, theme, cx) } else { None };
        let ceo = self.ceo().map(|(_, ceo)| ceo.name.clone());
        let brief = self.ceo_brief().map(|brief| brief.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" "));
        let link = |label: String| {
            div()
                .id("home-edit-brief")
                .flex_none()
                .text_color(brand::apricot())
                .cursor_pointer()
                .hover(|this| this.text_color(brand::fox_orange()))
                .child(label)
        };
        let building = goal.or_else(|| ceo.map(|ceo| {
            let line = div().flex().items_center().gap_2().min_w_0().text_sm().text_color(theme.muted_foreground);
            match brief {
                Some(brief) => line
                    .child(div().min_w_0().truncate().child(t!("home.building", brief = brief)))
                    .child(probed(
                        "home-edit-brief",
                        link(t!("home.edit_brief").into()).on_click(cx.listener(|this, _, _, cx| this.edit_ceo_brief(cx))),
                    )),
                None => line.child(probed(
                    "home-edit-brief",
                    link(t!("home.tell_ceo", ceo = ceo).into()).on_click(cx.listener(|this, _, _, cx| {
                        this.co.ceo_reply = true;
                        cx.notify();
                    })),
                )),
            }
        }));
        let pill = |id: &'static str, label: std::borrow::Cow<'static, str>, glyph: &'static [u8]| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.0))
                .h(px(34.0))
                .px(px(11.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(|this| this.border_color(theme.ring))
                .child(icon(glyph).size(px(13.0)).text_color(theme.foreground))
                .child(label)
        };
        div()
            .flex()
            .items_end()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family(crate::tokens::fonts::headline())
                            .text_size(px(32.0))
                            .line_height(px(34.0))
                            .text_color(brand::cream())
                            .truncate()
                            .child(company.name.clone()),
                    )
                    .children(building),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap_2()
                    .child(probed(
                        "home-org",
                        pill("home-org", t!("co.org_chart"), NETWORK).on_click(cx.listener(|this, _, _, cx| this.go(Page::Org, cx))),
                    ))
                    .child(probed(
                        "home-hire",
                        pill("home-hire", t!("home.hire"), PLUS)
                            .on_click(cx.listener(|this, _, window, cx| this.open_new_fox(window, cx))),
                    )),
            )
    }

    /// Edit brief: the brief in a box, with Save and Cancel.
    fn brief_editor(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, ceo) = self.ceo()?;
        if !self.co.ceo_reply {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t!("home.brief_question", ceo = ceo.name)))
                .child(probed("home-ceo-reply", self.onboarding.brief.clone()))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(probed(
                            "home-brief-cancel",
                            Button::new("home-brief-cancel", t!("common.cancel")).variant(ButtonVariant::Ghost).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.co.ceo_reply = false;
                                    cx.notify();
                                },
                            )),
                        ))
                        .child(probed(
                            "home-ceo-send",
                            crate::shell::pages::onboarding::pill_button(
                                "home-ceo-send",
                                t!("home.send_to", name = ceo.name).into_owned(),
                                false,
                                cx.listener(|this, _, window, cx| this.reply_to_ceo(window, cx)),
                            ),
                        )),
                )
                .into_any_element(),
        )
    }

    /// One slim line while setup isn't done: a ring, the next step, "1 of 2", Hide.
    fn setup_line(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let progress = Progress::of(company);
        let done = progress.done();
        // While the CEO drafts the first tasks, "give it a first task" would contradict the card.
        if done >= Progress::STEPS || self.company_ui().setup_hidden || self.drafting_ceo(&company.path).is_some() {
            return None;
        }
        let (lead, next) = match progress.worker {
            Some(worker) => (t!("home.is_ready", name = worker.name).into_owned(), t!("home.next_task", name = worker.name).into_owned()),
            None => (t!("home.welcome", company = company.name).into_owned(), t!("home.next_hire").into_owned()),
        };
        Some(probed(
            "home-setup",
            div()
                .id("setup-card")
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py(px(10.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .child(crate::shell::pages::settings_page::progress_ring(done, Progress::STEPS, 22.0, theme))
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(lead))
                .child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(next))
                .child(div().flex_1())
                .child(div().flex_none().text_color(theme.muted_foreground).child(t!("home.steps", done = done, total = Progress::STEPS)))
                .child(probed(
                    "setup-hide",
                    div()
                        .id("setup-hide")
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .hover(|this| this.text_color(theme.foreground))
                        .child(t!("home.hide"))
                        .on_click(cx.listener(|this, _, _, cx| this.update_company_ui(|ui| ui.setup_hidden = true, cx))),
                )),
        ))
    }

    /// Who Give someone a task goes to: the chosen worker, else the CEO, else the first one who
    /// can take tasks.
    pub(in crate::shell) fn composer_worker<'a>(&self, company: &'a CompanyView) -> Option<&'a FoxView> {
        let can = |fox: &&FoxView| !fox.pending && fox.blocked.is_none();
        let chosen = self.home.worker.as_deref().and_then(|id| company.profile(id)).filter(can);
        let ceo = self.ceo().and_then(|(_, ceo)| company.profile(&ceo.id)).filter(can);
        chosen.or(ceo).or_else(|| company.profiles.iter().find(can))
    }

    /// Give someone a task: a sentence, the worker, three ideas, Send.
    fn home_composer(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let worker = self.composer_worker(company);
        let row = match worker {
            None => div().text_sm().text_color(theme.muted_foreground).child(t!("home.hire_first")),
            Some(worker) => {
                let chip = div()
                    .id("home-worker")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(11.0))
                    .py(px(5.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|this| this.border_color(theme.ring))
                    .child(crate::shell::molecules::foxes::fox_avatar(&worker.name, worker.portrait.as_ref(), 18.0))
                    .child(worker.name.clone())
                    .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
                let mut picker = DropdownMenu::new("home-worker-menu", self.home.worker_open)
                    .side(Side::Bottom)
                    .width(px(220.0))
                    .trigger(probed("home-worker", chip))
                    .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                        this.home.worker_open = *open;
                        cx.notify();
                    }));
                for fox in company.profiles.iter().filter(|fox| !fox.pending && fox.blocked.is_none()) {
                    let id = fox.id.clone();
                    let label = match fox.role.as_deref().filter(|role| !role.is_empty()) {
                        Some(role) => format!("{} · {role}", fox.name),
                        None => fox.name.clone(),
                    };
                    picker = picker.item(MenuItem::new(label).checked(fox.id == worker.id).on_select(cx.listener(
                        move |this, _, _, cx| {
                            this.home.worker = Some(id.clone());
                            this.home.worker_open = false;
                            cx.notify();
                        },
                    )));
                }
                let has_tasks = company.task_rows().any(|row| row.task.is_some());
                let goal_chip = self.goal_picker(company, theme, cx);
                let becomes = has_tasks.then(|| {
                    div()
                        .text_xs()
                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                        .text_color(gpui::rgb(0x6f6e72))
                        .child(t!("home.becomes", id = company.home.next_id))
                });
                let ideas = ideas(worker.role.as_deref().unwrap_or_default()).map(|idea| {
                    div()
                        .id(SharedString::from(format!("home-idea-{idea}")))
                        .px_3()
                        .py(px(6.0))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .text_sm()
                        .cursor_pointer()
                        .hover(|this| this.border_color(theme.ring))
                        .active(|this| this.opacity(0.85))
                        .child(idea.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.home.text.update(cx, |input, cx| input.prefill(idea.clone(), cx));
                            cx.notify();
                        }))
                });
                let send = crate::shell::pages::onboarding::pill_button(
                    "home-send",
                    if self.home.busy { t!("home.sending").into() } else { t!("co.send").into() },
                    false,
                    cx.listener(|this, _, window, cx| this.send_home_task(window, cx)),
                );
                div()
                    .flex()
                    // With ideas the chips wrap, and Send sits at the bottom.
                    .when(has_tasks, |this| this.items_center())
                    .when(!has_tasks, |this| this.items_end())
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(picker)
                            .children(goal_chip)
                            .children(becomes)
                            .when(!has_tasks, |this| {
                                this.child(div().text_sm().text_color(theme.muted_foreground).child(t!("home.ideas"))).child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .on_children_prepainted(|bounds, _, _| crate::probe::record_all("home-idea-", &bounds))
                                        .children(ideas),
                                )
                            }),
                    )
                    .child(div().flex_none().child(probed("home-send", send)))
            },
        };
        let field = div()
            .id("home-task-field")
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .w_full()
            .cursor_text()
            // ↵ and ⌘↵ send, ⇧↵ breaks the line, as in every chat box; an IME's Return is its own.
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if crate::ui::input::sends_message(&event.keystroke, this.home.text.read(cx).is_composing()) {
                    cx.stop_propagation();
                    this.send_home_task(window, cx);
                }
            }))
            .child(div().w_full().child(self.home.text.clone()))
            .on_click(cx.listener(|this, _, window, cx| {
                let handle = this.home.text.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }));
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("home.give_task")))
            .child(probed("home-task", field))
            .child(row)
            .into_any_element()
    }

    /// The team: each worker with its role, manager, what it is doing and Message, then Hire
    /// someone.
    fn team_card(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let row = || div().flex().items_center().gap_3().px_4().py_3().border_t_1().border_color(theme.border);
        let rows = company.profiles.iter().enumerate().map(|(ix, fox)| {
            let state = worker_state(fox, &company.home);
            let manager = match manager_name(company, fox).as_str() {
                _ if state == WorkerState::NoManager => t!("home.no_manager_yet").into_owned(),
                "You" => t!("home.reports_to_you").into_owned(),
                name => t!("home.reports_to", name = name).into_owned(),
            };
            let role = fox.role.clone().filter(|role| !role.is_empty());
            let about = match role {
                Some(role) => format!("{role} · {manager}"),
                None => manager,
            };
            let drafting = self.drafting_ceo(&company.path) == Some(fox.id.as_str());
            let status = match state {
                _ if drafting => t!("home.drafting").into_owned(),
                WorkerState::Idle if !company.task_rows().any(|row| row.fox.as_deref() == Some(fox.id.as_str()) && row.task.is_some()) => {
                    t!("home.waiting_direction").into_owned()
                },
                state => state.label().to_string(),
            };
            let id = fox.id.clone();
            let message = (!fox.pending && fox.blocked.is_none()).then(|| {
                probed(
                    format!("home-message-{ix}"),
                    Button::new(("home-message", ix), t!("home.message")).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                        cx.listener(move |this, _, window, cx| {
                            // Message stays here: the row around it opens the bot's page.
                            cx.stop_propagation();
                            this.home.worker = Some(id.clone());
                            let handle = this.home.text.read(cx).focus_handle(cx);
                            window.focus(&handle, cx);
                            cx.notify();
                        }),
                    ),
                )
            });
            let page = crate::shell::molecules::foxes::bot_target(self.mode, company, &fox.id);
            let row = row()
                .id(("home-team-row", ix))
                .when_some(page, |this, page| {
                    this.cursor_pointer().hover(|this| this.bg(theme.accent)).on_click(cx.listener(move |this, _, _, cx| {
                        this.co.worker_tab = crate::shell::pages::bot_page::BotTab::default();
                        this.go(page.clone(), cx);
                    }))
                })
                .child(crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 36.0))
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
                                .min_w_0()
                                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(fox.name.clone()))
                                .child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(about)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(12.0))
                                .text_color(if drafting { brand::apricot() } else { state.text_color(theme) })
                                // The task-state token's shape and word.
                                .when_some(state.glyph().filter(|_| !drafting), |this, glyph| {
                                    this.child(probed(
                                        format!("home-team-glyph-{ix}-{}", glyph.name()),
                                        crate::shell::glyph_mark(glyph, 14.0, format!("home-team-{ix}"), theme, cx),
                                    ))
                                })
                                .child(status),
                        ),
                )
                .children(message);
            probed(format!("home-team-row-{ix}"), row.w_full())
        });
        let ceo = self.ceo().map(|(_, ceo)| ceo.name.clone());
        let hire = div()
            .id("home-team-hire")
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .text_color(brand::apricot())
            .cursor_pointer()
            .hover(|this| this.bg(theme.accent))
            .child(
                div()
                    .flex_none()
                    .size(px(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .border(px(1.5))
                    .border_dashed()
                    .border_color(gpui::rgb(0x5a4630))
                    .child(icon(PLUS).size(px(14.0)).text_color(brand::apricot())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(t!("home.hire_someone"))
                    .child(match ceo {
                        Some(ceo) => probed(
                            "home-ask-ceo",
                            div()
                                .id("home-ask-ceo")
                                .text_size(px(12.5))
                                .text_color(theme.muted_foreground)
                                .hover(|this| this.text_color(theme.foreground))
                                .child(t!("home.ask_ceo_team", ceo = ceo))
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, window, cx| this.ask_ceo_to_plan(window, cx))),
                        ),
                        None => div()
                            .text_size(px(12.5))
                            .text_color(theme.muted_foreground)
                            .child(t!("home.hire_line"))
                            .into_any_element(),
                    }),
            )
            .on_click(cx.listener(|this, _, window, cx| this.open_new_fox(window, cx)));
        div()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("home.team")))
                    .child(probed(
                        "home-team-org",
                        div()
                            .id("home-team-org")
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .hover(|this| this.text_color(theme.foreground))
                            .child(t!("home.open_org"))
                            .on_click(cx.listener(|this, _, _, cx| this.go(Page::Org, cx))),
                    )),
            )
            .children(rows)
            .child(crate::shell::templates::companies::probed_wide("home-team-hire", hire))
            .into_any_element()
    }

    /// This month: the budget, a bar, and what was spent.
    fn this_month(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let home = &company.home;
        let spent = if home.spend > 0.0 { t!("home.spent_so_far", usd = dollars(home.spend)).into_owned() } else { t!("home.no_spend").into_owned() };
        let limits: Vec<(&FoxView, f64)> =
            company.profiles.iter().filter_map(|fox| limit_usd(fox).map(|limit| (fox, limit))).collect();
        let (line, budget) = match (home.budget, limits.as_slice()) {
            (Some(budget), _) => (
                t!("home.of_this_month", spent = dollars(home.spend), budget = dollars(budget.monthly_usd)).into_owned(),
                Some(budget.monthly_usd),
            ),
            (None, []) => (t!("home.no_budgets", spent = spent).into_owned(), None),
            (None, [(fox, limit)]) => (t!("home.one_budget", name = fox.name, usd = dollars(*limit), spent = spent).into_owned(), Some(*limit)),
            (None, many) => {
                let total: f64 = many.iter().map(|(_, limit)| limit).sum();
                (t!("home.many_budgets", usd = dollars(total), count = many.len(), spent = spent).into_owned(), Some(total))
            },
        };
        let share = budget.filter(|budget| *budget > 0.0).map(|budget| (home.spend / budget).clamp(0.0, 1.0)).unwrap_or(0.0);
        let budgets = probed(
            "home-budgets",
            div()
                .id("home-budgets")
                .text_sm()
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|this| this.text_color(theme.foreground))
                .child(t!("home.budgets_link"))
                .on_click(cx.listener(|this, _, _, cx| this.go(Page::Spend, cx))),
        );
        div()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("home.this_month", month = month_name(&home.month))))
                    .child(budgets),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().text_sm().text_color(theme.muted_foreground).child(line))
                    .child(
                        div()
                            .h(px(6.0))
                            .rounded(px(6.0))
                            .bg(gpui::rgb(0x232326))
                            .child(crate::shell::atoms::changes::meter_fill(&format!("month-{}", company.path.display()), share as f32, 6.0, brand::fox_orange(), cx)),
                    ),
            )
            .into_any_element()
    }

    /// The goal the composer's task serves, when the company has open goals.
    fn composer_goal(&self, company: &CompanyView) -> Option<u32> {
        match self.home.goal {
            Some(choice) => choice.filter(|n| company.home.goals.iter().any(|goal| goal.n == *n && !goal.done)),
            None => company.home.goals.iter().find(|goal| !goal.done).map(|goal| goal.n),
        }
    }

    /// The goal chip: the chosen goal (or No goal) and a menu of the open ones.
    fn goal_picker(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open: Vec<&loomfox_core::goal::Goal> = company.home.goals.iter().filter(|goal| !goal.done).collect();
        if open.is_empty() {
            return None;
        }
        let chosen = self.composer_goal(company);
        let label = chosen
            .and_then(|n| open.iter().find(|goal| goal.n == n))
            .map(|goal| goal.title.clone())
            .unwrap_or_else(|| t!("home.no_goal").into());
        let chip = div()
            .id("home-goal")
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(11.0))
            .py(px(5.0))
            .max_w(px(260.0))
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .hover(|this| this.border_color(theme.ring))
            .child(crate::shell::organisms::home_work::target_icon(13.0))
            .child(div().min_w_0().truncate().child(label))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut menu = DropdownMenu::new("home-goal-menu", self.home.goal_open)
            .side(Side::Bottom)
            .width(px(260.0))
            .trigger(probed("home-goal", chip))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.home.goal_open = *open;
                cx.notify();
            }));
        for goal in open {
            let n = goal.n;
            menu = menu.item(MenuItem::new(goal.title.clone()).checked(chosen == Some(n)).on_select(cx.listener(
                move |this, _, _, cx| {
                    this.home.goal = Some(Some(n));
                    this.home.goal_open = false;
                    cx.notify();
                },
            )));
        }
        menu = menu.item(MenuItem::new(t!("home.no_goal")).checked(chosen.is_none()).on_select(cx.listener(|this, _, _, cx| {
            this.home.goal = Some(None);
            this.home.goal_open = false;
            cx.notify();
        })));
        Some(menu.into_any_element())
    }

    /// Send: a task from the sentence, given to the chosen worker and started.
    fn send_home_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.home.text.read(cx).text().trim().to_string();
        if text.is_empty() || self.home.busy {
            return;
        }
        let Some(worker) = self.current_company().and_then(|company| self.composer_worker(company)).map(|fox| fox.id.clone())
        else {
            return;
        };
        let goal = self.current_company().and_then(|company| self.composer_goal(company));
        if self.give_task(&worker, task_title(&text), text, goal, window, cx) {
            self.home.text.update(cx, |input, cx| input.prefill("", cx));
        }
    }

    /// Ask {CEO} to plan the team: a task for the CEO to propose hires from the brief.
    pub(in crate::shell) fn ask_ceo_to_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((company, ceo)) = self.ceo().map(|(company, ceo)| (company.name.clone(), ceo.id.clone())) else { return };
        let body = format!(
            "Read the brief in your memories (brief.md) and propose the team {company} needs to start: for each \
             person, a name, a role, who they report to and why. File each one with `loomfox worker create --name … \
             --role … --reports-to … --why \"…\"`; each becomes a hire the user approves in Needs you."
        );
        self.give_task(&ceo, "Plan the team".into(), body, None, window, cx);
    }

    /// A task for worker `fox`, in the company's first project (a code one if there is one; one
    /// is made when the company has none), started with the worker's agent. Its session opens as a tab; Home stays. False, with the
    /// reason on the page, when it can't start.
    pub(in crate::shell) fn give_task(
        &mut self,
        fox: &str,
        title: String,
        body: String,
        goal: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let refuse = |this: &mut Shell, error: String, cx: &mut Context<Shell>| {
            this.co.error = Some(error);
            cx.notify();
            false
        };
        let Some(company) = self.current_company() else { return false };
        let Some(profile) = company.profile(fox) else { return false };
        if let Some(blocked) = profile.blocked {
            return refuse(self, blocked.to_string(), cx);
        }
        let project = company
            .code_projects()
            .find(|(_, project)| !project.hidden)
            .map(|(ix, _)| ix)
            .or_else(|| company.projects.iter().position(|project| !project.hidden));
        // None: the company has no project yet, so the job makes one first.
        let project = project.and_then(|ix| company.projects.get(ix)).map(|project| project.path.clone());
        let (company_path, company_name) = (company.path.clone(), company.name.clone());
        if let Some(refusal) = loomfox_core::usage::launch_refusal(&company.path, fox) {
            return refuse(self, refusal, cx);
        }
        let installed = self.installed_agents();
        let spec = installed
            .iter()
            .find(|spec| spec.id == profile.agent)
            .cloned()
            .or_else(|| self.agents.default_agent())
            .or_else(|| installed.first().cloned());
        let Some(spec) = spec else {
            return refuse(self, self.agents.no_agent(), cx);
        };
        let new =
            NewTask { title, body, fox: Some(fox.to_string()), agent: Some(spec.id.clone()), goal, ..NewTask::default() };
        let root = self.root.clone();
        let numbers = self.loads.numbers();
        self.home.busy = true;
        self.co.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let project = match project {
                Some(path) => loomfox_core::Project::open(path),
                None => loomfox_core::project::for_task(&company_path, &company_name)?,
            };
            let made = task::create(&project, &new)?;
            let made = task::start(&project, &made)?;
            let read = crate::shell::loads::Read::now(&numbers, root);
            Ok::<_, String>((project, made, read))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.home.busy = false;
                match result {
                    Ok((project, made, read)) => {
                        this.show_read(read, cx);
                        let path = this.row_path(&made.dir).unwrap_or(made.dir.clone());
                        let prompt = crate::shell::organisms::tasks::task_prompt(&made.title, &made.body);
                        this.co.error = this.run_worktree_setup(&project, &made, cx);
                        this.open_tab_with(&path, Launch::Agent(spec), made.fox.clone(), Some(prompt), cx);
                    },
                    Err(error) => this.co.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
}

/// A Home section: its heading and rows, or one line saying what will show there.
fn section(heading: Div, rows: Vec<AnyElement>, empty: &str, theme: &Theme) -> AnyElement {
    let body = if rows.is_empty() {
        vec![div().px_4().py_3().child(quiet(empty, theme)).into_any_element()]
    } else {
        rows
    };
    div()
        .rounded(px(12.0))
        .border_1()
        .border_color(theme.border)
        .bg(brand::panel_raised())
        .child(div().px_4().py_3().child(heading))
        .child(div().border_t_1().border_color(theme.border).py_1().children(body))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{ideas, task_title};

    #[test]
    fn a_title_is_the_first_line_cut_at_a_word() {
        assert_eq!(task_title("Draft the shop page.\nWith prices."), "Draft the shop page");
        let long = "Write a one-page plan for the first month covering hiring, the shop page and the weekly posts";
        let title = task_title(long);
        assert!(title.ends_with('…') && title.chars().count() <= 61, "{title}");
        assert!(long.starts_with(title.trim_end_matches('…')));
    }

    #[test]
    fn ideas_follow_the_role() {
        assert_eq!(ideas("CEO")[1], "Who should we hire?");
        assert_eq!(ideas("Backend engineer")[0], "Fix the top bug");
        assert_eq!(ideas("Social media")[0], "Draft this week’s posts");
        assert_eq!(ideas("")[0], "Write a plan for this week");
    }
}
