//! Create worktree: a project's "+" and its New worktree row open this dialog. The bot (or you),
//! the project and where it runs; what it is made from (a name, a pull request or issue, an
//! existing branch, or an exact branch name) and from which base; and the agent. The branch is
//! `{bot}/{name}` (Aa: exactly as typed).

use gpui::{
    AnyElement, Context, Focusable, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use loomfox_core::github;

use crate::shell::Shell;
use crate::shell::molecules::foxes::fox_badge;
use crate::shell::organisms::menu::agent_mark;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, CHEVRONS_UP_DOWN, FOLDER_PLUS, GIT_BRANCH, GITHUB, MONITOR, SEARCH, SPARKLES, SQUARE_TERMINAL, TERMINAL, icon};
use crate::tokens::theme::Theme;
use crate::ui::dialog::{Modal, ModalTransition, close_button_at};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::{Align, Side};
use crate::ui::tooltip::Tooltip;

/// Two words for a new worktree's name, picked from the clock: "quiet-otter".
pub(in crate::shell) fn random_name(seed: u64) -> String {
    const FIRST: [&str; 16] = [
        "quiet", "brisk", "amber", "lucky", "misty", "sunny", "gentle", "bold", "calm", "clever", "swift", "merry",
        "silver", "cosy", "early", "bright",
    ];
    const SECOND: [&str; 16] = [
        "otter", "heron", "maple", "comet", "river", "pebble", "willow", "badger", "lark", "cedar", "harbor", "meadow",
        "finch", "ember", "brook", "falcon",
    ];
    let mixed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    format!("{}-{}", FIRST[(mixed >> 33) as usize % FIRST.len()], SECOND[(mixed >> 49) as usize % SECOND.len()])
}

/// A branch's last part from a worktree's name: lower case, words joined with `-`.
pub(in crate::shell) fn name_slug(name: &str) -> String {
    let slug = loomfox_core::fox::slug_or(name, "worktree");
    slug.chars().take(48).collect::<String>().trim_end_matches(['-', '_']).to_string()
}

/// What a new worktree is made from: the icon tabs under Create From.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum CreateFrom {
    /// A new branch from a name (or whatever the field recognises: `#1234`, a branch, a URL).
    #[default]
    Name,
    /// A pull request or issue on GitHub.
    GitHub,
    /// On top of an existing branch.
    Branch,
    /// A branch named exactly as typed.
    Custom,
}

impl CreateFrom {
    pub(in crate::shell) const ALL: [CreateFrom; 4] = [CreateFrom::Name, CreateFrom::GitHub, CreateFrom::Branch, CreateFrom::Custom];

    pub(in crate::shell) fn placeholder(self) -> &'static str {
        match self {
            CreateFrom::Name => "Type a name, #1234, branch or GitHub URL",
            CreateFrom::GitHub => "#1234, or a pull request or issue URL",
            CreateFrom::Branch => "An existing branch, like main or origin/fix-login",
            CreateFrom::Custom => "The exact branch name, like release/2.1",
        }
    }

    fn tip(self) -> &'static str {
        match self {
            CreateFrom::Name => "New from a name",
            CreateFrom::GitHub => "From a pull request or issue",
            CreateFrom::Branch => "From an existing branch",
            CreateFrom::Custom => "Exact branch name",
        }
    }

    fn id(self) -> &'static str {
        match self {
            CreateFrom::Name => "name",
            CreateFrom::GitHub => "github",
            CreateFrom::Branch => "branch",
            CreateFrom::Custom => "custom",
        }
    }
}

/// What Create makes: the task's title, its branch, the base it starts from, and the note the
/// agent gets (a pull request's or issue's link).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct Plan {
    pub title: String,
    pub branch: String,
    pub base: Option<String>,
    pub body: String,
}

/// What the field asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Ask {
    Ready(Plan),
    /// A pull request or issue, read with gh before anything is made.
    GitHub(github::Ref),
    /// Why it can't be made as typed.
    Wrong(String),
}

/// `branch`, or with `-2`, `-3`… after it when the repository has that branch already.
pub(in crate::shell) fn unique_branch(branch: String, branches: &[String]) -> String {
    let taken = |name: &str| branches.iter().any(|have| have == name || have.strip_prefix("origin/") == Some(name));
    if !taken(&branch) {
        return branch;
    }
    (2..).map(|n| format!("{branch}-{n}")).find(|name| !taken(name)).unwrap_or(branch)
}

/// What `from` and the field's `text` make. `fallback` names it when the field is empty,
/// `owner` heads its branch (`{owner}/{task}`), `branches` are the repository's, `base` the
/// picked base.
pub(in crate::shell) fn plan(from: CreateFrom, text: &str, fallback: &str, owner: &str, branches: &[String], base: Option<&str>) -> Ask {
    let text = text.trim();
    let named = |title: &str, base: Option<String>| Plan {
        title: title.to_string(),
        branch: unique_branch(format!("{owner}/{}", name_slug(title)), branches),
        base,
        body: String::new(),
    };
    match from {
        CreateFrom::Name if text.is_empty() => Ask::Ready(named(fallback, base.map(str::to_string))),
        CreateFrom::Name => match github::parse_ref(text) {
            Some(reference) => Ask::GitHub(reference),
            None if branches.iter().any(|branch| branch == text) => plan(CreateFrom::Branch, text, fallback, owner, branches, base),
            None => Ask::Ready(named(text, base.map(str::to_string))),
        },
        CreateFrom::GitHub => match github::parse_ref(text) {
            Some(reference) => Ask::GitHub(reference),
            None => Ask::Wrong("Type #1234, or paste a pull request or issue URL.".into()),
        },
        CreateFrom::Branch if text.is_empty() => Ask::Wrong("Type the branch to start from.".into()),
        CreateFrom::Branch if !branches.iter().any(|branch| branch == text) => Ask::Wrong(format!("There's no branch {text} here.")),
        CreateFrom::Branch => {
            let title = text.strip_prefix("origin/").unwrap_or(text).rsplit('/').next().unwrap_or(text);
            Ask::Ready(named(title, Some(text.to_string())))
        },
        CreateFrom::Custom if text.is_empty() => Ask::Wrong("Type the branch name.".into()),
        CreateFrom::Custom => Ask::Ready(Plan { title: text.to_string(), branch: text.to_string(), base: base.map(str::to_string), body: String::new() }),
    }
}

/// A pull request or issue, read with gh: its title names it; a pull request starts from its
/// branch (fetched from origin when it isn't here), an issue from `base`.
pub(in crate::shell) fn plan_from_item(item: &github::Item, owner: &str, branches: &[String], base: Option<&str>) -> Plan {
    let start = match (item.pull, &item.head) {
        (true, Some(head)) if branches.iter().any(|branch| branch == head) => Some(head.clone()),
        (true, Some(head)) => Some(format!("origin/{head}")),
        _ => base.map(str::to_string),
    };
    Plan {
        title: item.title.clone(),
        branch: unique_branch(format!("{owner}/{}", name_slug(&item.title)), branches),
        base: start,
        body: item.url.clone(),
    }
}

/// The bot a new worktree starts with: the one whose "+" opened it, if it can take work, else
/// you (None).
pub(in crate::shell) fn default_bot(opened_from: Option<&str>, can_work: &[String]) -> Option<String> {
    opened_from.filter(|fox| can_work.iter().any(|can| can == fox)).map(str::to_string)
}

impl Shell {
    /// Who a new worktree's branch is named after: the worker, else the user's first name.
    pub(in crate::shell) fn branch_owner(&self, fox: Option<&str>) -> String {
        match fox {
            Some(fox) => fox.to_string(),
            None => {
                let first = self.user_label().split_whitespace().next().unwrap_or_default().to_string();
                if self.user_named() { loomfox_core::fox::slug_or(&first, "me") } else { "me".into() }
            },
        }
    }

    /// What the dialog would make now; None without a project.
    pub(in crate::shell) fn new_worktree_ask(&self, cx: &gpui::App) -> Option<Ask> {
        let form = &self.tasks.new_task;
        let owner = self.branch_owner(form.fox.as_deref());
        let ask = plan(form.from, form.title.read(cx).text().as_ref(), &form.fallback, &owner, &form.branches, form.base.as_deref());
        Some(ask)
    }

    pub(in crate::shell) fn new_worktree_plan_from(&self, item: &github::Item) -> Plan {
        let form = &self.tasks.new_task;
        plan_from_item(item, &self.branch_owner(form.fox.as_deref()), &form.branches, form.base.as_deref())
    }

    /// The branch a new worktree gets (a check prints it).
    #[cfg(feature = "screenshot")]
    pub(in crate::shell) fn new_worktree_branch(&self, cx: &gpui::App) -> String {
        match self.new_worktree_ask(cx) {
            Some(Ask::Ready(plan)) => plan.branch,
            Some(Ask::GitHub(reference)) => format!("{}/… (from #{})", self.branch_owner(self.tasks.new_task.fox.as_deref()), reference.number),
            _ => format!("{}/…", self.branch_owner(self.tasks.new_task.fox.as_deref())),
        }
    }

    /// A tab under Create From: the field's placeholder follows it.
    pub(in crate::shell) fn set_create_from(&mut self, from: CreateFrom, cx: &mut Context<Self>) {
        self.tasks.new_task.from = from;
        self.tasks.new_task.title.update(cx, |input, cx| input.set_placeholder(from.placeholder(), cx));
        cx.notify();
    }

    /// Whether the GitHub tab works: gh signed in, and the globe uses it.
    pub(in crate::shell) fn check_new_worktree_github(&mut self, cx: &mut Context<Self>) {
        let globe = self.clone_globe();
        let job = cx.background_executor().spawn(async move { globe.as_deref().map(github::check) });
        cx.spawn(async move |this, cx| {
            let access = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tasks.new_task.gh_ready = matches!(access, Some(github::Access::Ready(_)));
                cx.notify();
            });
        })
        .detach();
    }

    /// The company's bots that can take work.
    fn working_bots(&self) -> Vec<String> {
        let Some(company) = self.company_view() else { return Vec::new() };
        company.foxes.iter().filter(|fox| company.profile(fox).is_none_or(|p| p.blocked.is_none())).cloned().collect()
    }

    /// Create worktree.
    pub(in crate::shell) fn new_worktree_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.company_view() else { return div().into_any_element() };
        let form = &self.tasks.new_task;
        let Some(project) = company.projects.get(form.project) else { return div().into_any_element() };
        let code = project.repo.is_some();
        let label = |text: &'static str| div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(text);
        let optional = |text: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(label(text))
                .child(div().text_xs().text_color(theme.muted_foreground).child("Optional"))
        };
        // A dropdown's face: full width, quiet outline.
        let field = |id: &'static str, open: bool, lead: AnyElement, text: String, tail: Option<AnyElement>| {
            div()
                .id(id)
                .w_full()
                .h(px(44.0))
                .px(px(14.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(if open { brand::fox_orange().opacity(0.7) } else { theme.border })
                .bg(theme.background)
                .cursor_pointer()
                .text_sm()
                .hover(|style| style.border_color(theme.muted_foreground.opacity(0.5)))
                .child(lead)
                .child(div().flex_1().min_w_0().truncate().child(text))
                .children(tail)
                .child(icon(CHEVRON_DOWN).size(px(14.0)).text_color(theme.muted_foreground))
        };

        // Bot: you, then the company's bots that can take work. The branch follows it.
        let bot_face = match form.fox.as_deref() {
            Some(fox) => fox_badge(&company.fox_name(fox), company.profile(fox).and_then(|p| p.portrait.as_ref()), 20.0),
            None => self.user_avatar(20.0, theme),
        };
        let bot_name = form.fox.as_deref().map(|fox| company.fox_name(fox)).unwrap_or_else(|| "You".into());
        let mut bots = DropdownMenu::new("nt-bot", form.bot_open)
            .side(Side::Bottom)
            .align(Align::Start)
            .full_width(true)
            .trigger(probed("nt-bot", field("nt-bot-trigger", form.bot_open, bot_face, bot_name, None)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tasks.new_task.bot_open = *open;
                cx.notify();
            }))
            .item(MenuItem::new("You").icon(self.user_avatar(18.0, theme)).checked(form.fox.is_none()).on_select(cx.listener(|this, _, _, cx| {
                this.tasks.new_task.bot_open = false;
                this.pick_new_worktree_assignee(None, cx);
            })));
        for fox in self.working_bots() {
            let profile = company.profile(&fox);
            let id = fox.clone();
            bots = bots.item(
                MenuItem::new(company.fox_name(&fox))
                    .icon(fox_badge(&company.fox_name(&fox), profile.and_then(|p| p.portrait.as_ref()), 18.0))
                    .checked(form.fox.as_deref() == Some(fox.as_str()))
                    .on_select(cx.listener(move |this, _, _, cx| {
                        this.tasks.new_task.bot_open = false;
                        this.pick_new_worktree_assignee(Some(id.clone()), cx);
                    })),
            );
        }

        // Project, with Add project beside its label, and where it runs.
        let mut projects = DropdownMenu::new("nt-project", form.project_open)
            .side(Side::Bottom)
            .align(Align::Start)
            .full_width(true)
            .trigger(probed(
                "nt-project",
                field("nt-project-trigger", form.project_open, crate::shell::molecules::project_tile::project_tile(project, 18.0), project.name.clone(), None),
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tasks.new_task.project_open = *open;
                cx.notify();
            }));
        for (ix, other) in company.projects.iter().enumerate() {
            projects = projects.item(
                MenuItem::new(other.name.clone())
                    .icon(crate::shell::molecules::project_tile::project_tile(other, 18.0))
                    .checked(ix == form.project)
                    .on_select(cx.listener(move |this, _, window, cx| {
                        this.tasks.new_task.project_open = false;
                        this.pick_new_worktree_project(ix, window, cx);
                    })),
            );
        }
        let add_project = self.add_project_menu_in(
            "nt-add-project",
            form.add_open,
            |this, open| this.tasks.new_task.add_open = open,
            true,
            probed(
                "nt-add-project",
                div()
                    .id("nt-add-project-trigger")
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(brand::panel_raised()))
                    .child(icon(FOLDER_PLUS).size(px(14.0)).text_color(theme.muted_foreground)),
            ),
            cx,
        );
        let run_on = DropdownMenu::new("nt-run-on", form.run_open)
            .side(Side::Bottom)
            .align(Align::Start)
            .full_width(true)
            .trigger(probed(
                "nt-run-on",
                field("nt-run-on-trigger", form.run_open, icon(MONITOR).size(px(15.0)).text_color(theme.muted_foreground).into_any_element(), "Local Mac".into(), None),
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tasks.new_task.run_open = *open;
                cx.notify();
            }))
            .item(MenuItem::new("Local Mac").icon_svg(MONITOR).checked(true).on_select(cx.listener(|this, _, _, cx| {
                this.tasks.new_task.run_open = false;
                cx.notify();
            })));
        let columns = div()
            .flex()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(div().h(px(22.0)).flex().items_center().justify_between().child(label("Project")).child(add_project))
                    .child(projects),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(div().h(px(22.0)).flex().items_center().child(label("Run on")))
                    .child(run_on),
            );

        // Create From: the base branch, the tabs, and the field.
        let base_label = form.base.clone().unwrap_or_else(|| "HEAD".into());
        let mut bases = DropdownMenu::new("nt-base", form.base_open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(240.0))
            .trigger(probed(
                "nt-base",
                div()
                    .id("nt-base-trigger")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(9.0))
                    .h(px(26.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                    .text_size(px(12.0))
                    .hover(|style| style.bg(brand::panel_raised()))
                    .child(icon(GIT_BRANCH).size(px(12.0)).text_color(theme.muted_foreground))
                    .child(base_label)
                    .child(icon(CHEVRONS_UP_DOWN).size(px(12.0)).text_color(theme.muted_foreground)),
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tasks.new_task.base_open = *open;
                cx.notify();
            }));
        for branch in form.branches.iter().take(16) {
            let pick = branch.clone();
            bases = bases.item(MenuItem::new(branch.clone()).checked(form.base.as_deref() == Some(branch.as_str())).on_select(cx.listener(
                move |this, _, _, cx| {
                    this.tasks.new_task.base_open = false;
                    this.tasks.new_task.base = Some(pick.clone());
                    cx.notify();
                },
            )));
        }
        let tabs = div().flex().gap(px(6.0)).border_b_1().border_color(theme.border).children(CreateFrom::ALL.into_iter().map(|from| {
            let on = form.from == from;
            let disabled = from == CreateFrom::GitHub && !form.gh_ready;
            let tint = if on { brand::apricot() } else { theme.muted_foreground };
            let glyph: AnyElement = match from {
                CreateFrom::Name => icon(SPARKLES).size(px(15.0)).text_color(tint).into_any_element(),
                CreateFrom::GitHub => icon(GITHUB).size(px(15.0)).text_color(tint).into_any_element(),
                CreateFrom::Branch => icon(GIT_BRANCH).size(px(15.0)).text_color(tint).into_any_element(),
                CreateFrom::Custom => div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child("Aa").into_any_element(),
            };
            let tab = div()
                .id(SharedString::from(format!("nt-from-{}", from.id())))
                .w(px(44.0))
                .h(px(34.0))
                .mb(px(-1.0))
                .flex()
                .items_center()
                .justify_center()
                .border_b_2()
                .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                .text_color(if on { brand::apricot() } else { theme.muted_foreground })
                .when(disabled, |this| this.opacity(0.4))
                .when(!disabled, |this| {
                    this.cursor_pointer().hover(|style| style.text_color(theme.foreground)).on_click(cx.listener(move |this, _, window, cx| {
                        this.set_create_from(from, cx);
                        let handle = this.tasks.new_task.title.read(cx).focus_handle(cx);
                        window.focus(&handle, cx);
                    }))
                })
                .child(glyph);
            let tip = if disabled { "Connect GitHub (Add project › Clone from GitHub) to start from a pull request or issue" } else { from.tip() };
            probed(format!("nt-from-{}", from.id()), Tooltip::new(SharedString::from(format!("nt-from-tip-{}", from.id())), tip).trigger(tab))
        }));
        let search = div()
            .h(px(44.0))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(icon(SEARCH).size(px(14.0)).text_color(theme.muted_foreground))
            .child(crate::shell::templates::companies::probed_wide("nt-name-field", div().flex_1().min_w_0().child(form.title.clone())));
        let create_from = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().flex().items_center().justify_between().child(optional("Create From")).when(code, |this| this.child(bases)))
            .child(tabs)
            .child(search);

        // Agent: Claude Code first by default; a blank terminal only for you.
        let installed = self.installed_agents();
        let picked = form.agent.as_deref().and_then(|id| installed.iter().find(|spec| spec.id == id));
        let (agent_lead, agent_name): (AnyElement, String) = match picked {
            Some(spec) => (agent_mark(&spec.id, &spec.name, 16.0).into_any_element(), spec.name.clone()),
            None => (icon(SQUARE_TERMINAL).size(px(15.0)).text_color(theme.muted_foreground).into_any_element(), "Blank terminal".into()),
        };
        let mut agents = DropdownMenu::new("nt-agent", form.agent_open)
            .side(Side::Top)
            .align(Align::Start)
            .full_width(true)
            .trigger(probed(
                "nt-agent",
                field(
                    "nt-agent-trigger",
                    form.agent_open,
                    agent_lead,
                    agent_name,
                    Some(icon(TERMINAL).size(px(13.0)).text_color(theme.muted_foreground).into_any_element()),
                ),
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tasks.new_task.agent_open = *open;
                cx.notify();
            }));
        for spec in &installed {
            let id = spec.id.clone();
            agents = agents.item(
                MenuItem::new(spec.name.clone())
                    .icon(agent_mark(&spec.id, &spec.name, 16.0))
                    .checked(form.agent.as_deref() == Some(spec.id.as_str()))
                    .on_select(cx.listener(move |this, _, _, cx| {
                        this.tasks.new_task.agent_open = false;
                        this.tasks.new_task.agent = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        if form.fox.is_none() {
            agents = agents.separator().item(MenuItem::new("Blank terminal").icon_svg(SQUARE_TERMINAL).checked(form.agent.is_none()).on_select(
                cx.listener(|this, _, _, cx| {
                    this.tasks.new_task.agent_open = false;
                    this.tasks.new_task.agent = None;
                    cx.notify();
                }),
            ));
        }

        let body = div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(div().flex().flex_col().gap(px(7.0)).child(label("Bot")).child(bots))
            .child(columns)
            .child(create_from)
            .child(div().flex().flex_col().gap(px(7.0)).child(optional("Agent")).child(agents))
            .when_some(form.error.clone(), |this, error| this.child(crate::shell::organisms::tasks::error_box(error, theme)));

        let busy = form.busy;
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .justify_end()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("nt-footer-", &bounds))
            .child(
                div()
                    .id("nt-create")
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .pl(px(16.0))
                    .pr(px(8.0))
                    .h(px(40.0))
                    .rounded(px(10.0))
                    .bg(brand::fox_orange())
                    .text_color(brand::ink())
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(busy, |this| this.opacity(0.6))
                    .when(!busy, |this| {
                        this.cursor_pointer().hover(|style| style.opacity(0.92)).on_click(cx.listener(|this, _, window, cx| this.create_task(window, cx)))
                    })
                    .child(if busy { "Creating…" } else { "Create" })
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(5.0))
                            .bg(brand::ink().opacity(0.14))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child("⌘↵"),
                    ),
            );
        let close = cx.listener(|this, _: &(), _, cx| {
            this.tasks.new_task.open = false;
            cx.notify();
        });
        let panel = div()
            .id("nt-panel")
            .relative()
            .w(px(540.0))
            .p(px(28.0))
            .flex()
            .flex_col()
            .rounded(px(16.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.card)
            .text_color(theme.foreground)
            .text_sm()
            .shadow(vec![gpui::BoxShadow {
                color: gpui::black().opacity(0.45),
                offset: gpui::point(px(0.0), px(24.0)),
                blur_radius: px(60.0),
                spread_radius: px(-12.0),
                inset: false,
            }])
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).mb(px(24.0)).child("Create worktree"))
            .child(
                div()
                    .id("nt-body")
                    .track_focus(&form.focus)
                    // Before the fields see it: ⌘↵ creates from any of them.
                    .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" && event.keystroke.modifiers.platform {
                            cx.stop_propagation();
                            this.create_task(window, cx);
                        }
                    }))
                    .child(body),
            )
            .child(div().mt(px(28.0)).child(footer))
            .child(close_button_at("nt-close", px(20.0), move |window, cx| close(&(), window, cx), cx));
        Modal::new("new-task", form.open)
            .scrim_color(gpui::black().opacity(0.55))
            .transition(ModalTransition::DIALOG_NEW_YORK)
            .initial_focus(form.title.read(cx).focus_handle(cx))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.tasks.new_task.open = false;
                    cx.notify();
                }
            }))
            .panel(panel)
            .into_any_element()
    }

    /// Opens the dialog for `fox` from outside it (a bot's "+" or "New task for {name}"): that
    /// bot, with its own agent. None is a worktree for you.
    pub(in crate::shell) fn assign_new_worktree(&mut self, fox: Option<String>, cx: &mut Context<Self>) {
        let fox = default_bot(fox.as_deref(), &self.working_bots());
        let installed = self.installed_agents();
        let own = fox
            .as_deref()
            .and_then(|fox| self.company_view()?.profile(fox).map(|profile| profile.agent.clone()))
            .filter(|agent| installed.iter().any(|spec| spec.id == *agent));
        let for_worker = fox.is_some();
        self.pick_new_worktree_assignee(fox, cx);
        let form = &mut self.tasks.new_task;
        form.for_worker = for_worker;
        if let Some(agent) = own {
            form.agent = Some(agent);
        }
    }

    /// Bot: the agent stays unless it was a blank terminal, which only you can have.
    fn pick_new_worktree_assignee(&mut self, fox: Option<String>, cx: &mut Context<Self>) {
        let placeholder = if fox.is_some() {
            "What needs doing, and how to tell it's done."
        } else {
            "What this worktree is for. The agent gets it as its first message."
        };
        self.tasks.new_task.body.update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        let fallback = self
            .agents
            .default_agent()
            .map(|spec| spec.id)
            .or_else(|| self.installed_agents().first().map(|spec| spec.id.clone()));
        let form = &mut self.tasks.new_task;
        form.fox = fox;
        if form.fox.is_some() && form.agent.is_none() {
            form.agent = fallback;
        }
        cx.notify();
    }

    /// Project: another project, with its branches.
    pub(in crate::shell) fn pick_new_worktree_project(&mut self, ix: usize, _window: &mut Window, cx: &mut Context<Self>) {
        let repo = self.company_view().and_then(|company| company.projects.get(ix)).and_then(|p| p.repo.clone());
        let form = &mut self.tasks.new_task;
        form.project = ix;
        form.current = repo.as_deref().and_then(loomfox_core::git::current_branch);
        // Yours first, then origin's (fetched again when the worktree is made).
        form.branches = repo
            .as_deref()
            .map(|repo| [loomfox_core::git::local_branches(repo), loomfox_core::git::remote_branches(repo)].concat())
            .unwrap_or_default();
        form.base = repo
            .as_deref()
            .and_then(loomfox_core::git::default_base)
            .or_else(|| form.current.clone())
            .or_else(|| form.branches.first().cloned());
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branches() -> Vec<String> {
        ["main", "fern/booking-form", "origin/main", "origin/bram/slots"].map(String::from).to_vec()
    }

    #[test]
    fn names_are_two_words_and_slug_into_a_branch() {
        let name = random_name(42);
        assert_eq!(name.split('-').count(), 2, "{name}");
        assert_eq!(name_slug("Fix the Booking calendar"), "fix-the-booking-calendar");
        assert_eq!(name_slug(""), "worktree");
    }

    #[test]
    fn a_name_makes_a_bot_branch_from_the_picked_base() {
        let ask = plan(CreateFrom::Name, "Fix the calendar", "quiet-otter", "fern", &branches(), Some("main"));
        let Ask::Ready(plan) = ask else { panic!("{ask:?}") };
        assert_eq!((plan.title.as_str(), plan.branch.as_str(), plan.base.as_deref()), ("Fix the calendar", "fern/fix-the-calendar", Some("main")));
        let Ask::Ready(empty) = super::plan(CreateFrom::Name, "  ", "quiet-otter", "me", &branches(), Some("main")) else { panic!() };
        assert_eq!((empty.title.as_str(), empty.branch.as_str()), ("quiet-otter", "me/quiet-otter"), "an empty field takes the fallback name");
        let Ask::Ready(taken) = super::plan(CreateFrom::Name, "booking form", "x", "fern", &branches(), Some("main")) else { panic!() };
        assert_eq!(taken.branch, "fern/booking-form-2", "a branch that exists gets a number");
    }

    #[test]
    fn the_name_tab_recognises_pull_requests_and_branches() {
        assert_eq!(plan(CreateFrom::Name, "#12", "x", "fern", &branches(), None), Ask::GitHub(github::Ref { number: 12, pull: None }));
        let Ask::Ready(on_branch) = plan(CreateFrom::Name, "origin/bram/slots", "x", "fern", &branches(), Some("main")) else { panic!() };
        assert_eq!((on_branch.branch.as_str(), on_branch.base.as_deref()), ("fern/slots", Some("origin/bram/slots")));
    }

    #[test]
    fn the_other_tabs_ask_for_what_they_name() {
        assert!(matches!(plan(CreateFrom::GitHub, "fix login", "x", "me", &branches(), None), Ask::Wrong(_)));
        assert!(matches!(plan(CreateFrom::Branch, "nope", "x", "me", &branches(), None), Ask::Wrong(_)));
        let Ask::Ready(exact) = plan(CreateFrom::Custom, "release/2.1", "x", "me", &branches(), Some("main")) else { panic!() };
        assert_eq!((exact.branch.as_str(), exact.base.as_deref()), ("release/2.1", Some("main")), "Aa takes the name exactly");
        let item = github::Item { pull: true, number: 7, title: "Paginate slots".into(), url: "https://github.com/o/r/pull/7".into(), head: Some("bram/slots".into()) };
        let from_pr = plan_from_item(&item, "fern", &branches(), Some("main"));
        assert_eq!((from_pr.branch.as_str(), from_pr.base.as_deref(), from_pr.body.as_str()), ("fern/paginate-slots", Some("origin/bram/slots"), "https://github.com/o/r/pull/7"));
    }

    #[test]
    fn the_bot_defaults_to_the_one_whose_plus_opened_it() {
        let can = ["fern".to_string(), "bram".to_string()];
        assert_eq!(default_bot(Some("fern"), &can).as_deref(), Some("fern"));
        assert_eq!(default_bot(None, &can), None, "from a project's +: you");
        assert_eq!(default_bot(Some("scout"), &can), None, "a bot that can't take work: you");
    }
}
