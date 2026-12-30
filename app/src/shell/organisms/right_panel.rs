//! Code mode's right panel: a row of icon tabs (Files, Agents, Source control, Checks, MCP
//! servers), the chosen one underlined, and what each shows for the selected worktree.
//!
//! - Files: the company folder's tree ([`FilesPanel`](super::files_panel::FilesPanel)).
//! - Agents: every live agent session in the company, those that need you first.
//! - Source control: the branch and how far ahead it is, a commit message, Commit (or ask the
//!   bot to), the uncommitted files (each opens a diff tab), and the way into the base branch.
//! - Checks: the project's `[checks]`, how each last went.
//! - MCP servers: what the selected session's agent can use ([`super::mcp_panel`]).

use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, Div, FontWeight, Hsla, SharedString, Window, div, prelude::*, px, rgb};

use crate::data::RunView;
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::organisms::review_changes::{CheckState, check_glyph, check_line};
use crate::tokens::brand;
use crate::tokens::icons::{FILE, GIT_BRANCH, LAYOUT_GRID, LIST_CHECKS, PLUG, SEARCH, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::scroll_area::ScrollArea;
use crate::ui::switch::Switch;
use crate::ui::tooltip::Tooltip;

/// The tabs: icon and name.
const TABS: [(&[u8], &str); 5] =
    [(FILE, "panel.files"), (LAYOUT_GRID, "panel.agents"), (GIT_BRANCH, "panel.source_control"), (LIST_CHECKS, "panel.checks"), (PLUG, "mcp.tab")];

/// The tab strip's height; each tab is as tall, so its underline sits on the strip's edge.
const RIGHT_TABS_H: f32 = 44.0;

/// The MCP servers tab's place in [`TABS`].
pub(in crate::shell) const MCP_TAB: usize = 4;

/// The section headings' warm white, and the cards' border.
fn heading() -> Hsla {
    brand::done()
}

/// A heading row: the tab's name on the left, a figure on the right.
fn section_head(title: &str, right: Option<String>, theme: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .px_4()
        .pt_3()
        .pb_2()
        .child(div().text_size(px(12.5)).font_weight(FontWeight::BOLD).text_color(heading()).child(title.to_string()))
        .child(div().flex_1())
        .when_some(right, |this, right| {
            this.child(div().font_features(crate::tokens::fonts::numeric()).text_size(px(12.0)).text_color(theme.muted_foreground).child(right))
        })
}

/// A bordered card.
fn card(theme: &Theme) -> Div {
    div().p(px(12.0)).rounded(px(10.0)).border_1().border_color(theme.border).bg(rgb(0x121214))
}

/// A group's name inside a tab ("Needs you", "Changes · 3").
fn group_name(text: String, theme: &Theme) -> Div {
    div().pt_2().pb_1().px_1().text_size(px(14.0)).text_color(theme.foreground).child(text)
}

/// A paragraph of muted help.
fn help(text: String, theme: &Theme) -> Div {
    div().px_1().pt_1().text_size(px(12.0)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text)
}

/// The panel's main action: a light pill, as the board's primary button.
fn light_pill(id: &'static str, label: SharedString, disabled: bool, theme: &Theme) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .h(px(40.0))
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .bg(if disabled { theme.secondary } else { theme.foreground })
        .text_color(if disabled { theme.muted_foreground } else { theme.background })
        .when(!disabled, |this| this.cursor_pointer().hover(|this| this.bg(brand::done())))
        .child(label)
}

fn pill(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id, label).variant(ButtonVariant::Outline).size(ButtonSize::Compact).rounded_full()
}

impl Shell {
    /// The right panel: tabs, then the chosen tab.
    pub(in crate::shell) fn right_panel_view(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        if let Some(row) = self.selected_row() {
            self.want_work(&row.path.clone(), cx);
        }
        let tabs = TABS.iter().enumerate().map(|(ix, (glyph, label))| {
            let selected = ix == self.right_tab;
            Tooltip::new(("right-tab-tip", ix), t!(*label)).trigger(crate::shell::pages::onboarding::probed(
                format!("right-tab-{ix}"),
                div()
                    .id(("right-tab", ix))
                    // The strip's height, not h_full: the tooltip's wrapper doesn't stretch, and
                    // the underline has to sit on the strip's bottom edge.
                    .h(px(RIGHT_TABS_H))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .border_b_2()
                    .border_color(if selected { brand::fox_orange() } else { gpui::transparent_black() })
                    .cursor_pointer()
                    .child(icon(glyph).size(px(16.0)).text_color(if selected { theme.foreground } else { theme.muted_foreground }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.right_tab = ix;
                        if ix == MCP_TAB {
                            this.mcp_opened(cx);
                        }
                        cx.notify();
                    })),
            ))
        }).collect::<Vec<_>>();
        let content = match self.right_tab {
            1 => self.agents_tab(theme, cx),
            2 => self.source_control_tab(theme, cx),
            3 => self.checks_tab(theme, cx),
            MCP_TAB => self.mcp_tab(theme, cx),
            _ => self.files_tab(theme, cx),
        };
        div()
            .flex_none()
            .w(px(crate::shell::RIGHT_PANEL))
            .h_full()
            .flex()
            .flex_col()
            .bg(brand::panel())
            .border_l_1()
            .border_color(theme.border)
            .child(div().flex_none().h(px(RIGHT_TABS_H)).flex().px_2().border_b_1().border_color(theme.border).children(tabs))
            .child(div().flex_1().min_h_0().flex().flex_col().child(content))
    }

    fn files_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let company = self.current_company().map(|company| company.path.clone());
        let folder = company.as_ref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                section_head(&t!("panel.files"), None, theme).child(
                    div()
                        .id("files-search")
                        .cursor_pointer()
                        .child(icon(SEARCH).size(px(15.0)).text_color(theme.muted_foreground))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.files.update(cx, |files, cx| files.search(false, window, cx));
                        })),
                ),
            )
            .child(div().flex_1().min_h_0().flex().flex_col().child(self.files_body(cx)))
            .when_some(folder, |this, folder| {
                this.child(help(t!("panel.files_help", folder = folder).into(), theme).px_4().pb_3())
            })
            .into_any_element()
    }

    fn files_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let company = self.current_company().map(|company| company.path.clone());
        let code = self.selected_row().filter(|row| row.exists).map(|row| row.path.clone());
        let active = self.active_tab().and_then(|tab| match &tab.tab {
            crate::tabs::Tab::Viewer(view) => Some(view.read(cx).path().to_path_buf()),
            crate::tabs::Tab::Markdown(view) => Some(view.read(cx).path().to_path_buf()),
            _ => None,
        });
        let known = self.current_company().map_or_else(Default::default, |company| {
            let mut repos: Vec<PathBuf> = company.rows.iter().map(|row| row.path.clone()).collect();
            let mains: Vec<PathBuf> = company.projects.iter().filter_map(|project| project.repo.clone()).collect();
            repos.extend(mains.iter().cloned());
            crate::shell::organisms::files_panel::Known { repos, managed: mains }
        });
        let synced = self.files.update(cx, |files, cx| files.sync(company, code, active, known, cx));
        let old_git = self.selected_row().is_some_and(|row| self.hooks_off_on_old_git(row.project));
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(old_git, |this| {
                this.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(brand::apricot())
                        .child(format!("{}.", loomfox_core::git::OLD_GIT_STATUS)),
                )
            })
            .child(div().flex_1().min_h_0().flex().flex_col().debug_selector(|| "files-slot".into()).child(if synced {
                // What it shows changed just now, mid-draw, where a notify comes too late for
                // this frame: drawn afresh.
                self.files.clone().into_any_element()
            } else {
                // Cached: terminal output and the rest of the window's redraws don't draw it
                // again; its own changes notify it.
                self.files.clone().cached(gpui::StyleRefinement::default().size_full()).into_any_element()
            }))
            .into_any_element()
    }

    // Agents.

    /// The company's live sessions: needing you, then running.
    pub(in crate::shell) fn live_runs(&self) -> (Vec<RunView>, Vec<RunView>) {
        let now = loomfox_core::time::now_secs();
        let Some(company) = self.current_company() else { return Default::default() };
        // A direct message's or a channel folder's run has no tab in Code to open: its chat shows it.
        let runs = || company.home.runs.iter().filter(|run| !run.project.is_empty());
        let mut needs: Vec<RunView> = runs().filter(|run| run.needs_you).cloned().collect();
        let mut running: Vec<RunView> = runs().filter(|run| !run.needs_you && run.running(now)).cloned().collect();
        needs.sort_by_key(|run| std::cmp::Reverse(run.last));
        running.sort_by_key(|run| std::cmp::Reverse(run.last));
        (needs, running)
    }

    fn agents_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (needs, running) = self.live_runs();
        let sessions = needs.len() + running.len();
        let bots = needs.iter().chain(&running).filter_map(|run| run.fox.clone()).collect::<std::collections::HashSet<_>>().len();
        let right = (sessions > 0).then(|| {
            let bots = crate::i18n::count(bots, "panel.bots");
            format!("{} · {bots}", crate::i18n::count(sessions, "panel.sessions"))
        });
        let mut body: Vec<AnyElement> = Vec::new();
        if !needs.is_empty() {
            body.push(group_name(t!("session.state.needs_you").into(), theme).into_any_element());
            body.extend(needs.iter().enumerate().map(|(ix, run)| self.run_card(ix, run, true, theme, cx)));
        }
        if !running.is_empty() {
            body.push(group_name(t!("panel.running").into(), theme).into_any_element());
            body.extend(running.iter().enumerate().map(|(ix, run)| self.run_card(100 + ix, run, false, theme, cx)));
        }
        if sessions == 0 {
            body.push(group_name(t!("panel.no_agents_running").into(), theme).into_any_element());
        }
        body.push(help(t!("panel.no_agents_help").into(), theme).into_any_element());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(section_head(&t!("panel.agents"), right, theme))
            .child(ScrollArea::new("agents-scroll").flex_1().min_h_0().child(div().px_3().pb_4().flex().flex_col().gap(px(8.0)).children(body)))
            .into_any_element()
    }

    fn run_card(&self, ix: usize, run: &RunView, needs: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.current_company() else { return div().into_any_element() };
        let profile = run.fox.as_deref().and_then(|fox| company.profile(fox));
        let name = run.fox.as_deref().map(|fox| crate::shell::molecules::foxes::display(profile, fox)).unwrap_or_else(|| self.user_label());
        let who = run.fox.clone().unwrap_or_else(|| "you".into());
        let agent = if run.agent.is_empty() { "agent".to_string() } else { run.agent.clone() };
        let glyph = Glyph::of(&run.state);
        let branch = run
            .worktree
            .as_ref()
            .and_then(|path| company.rows.iter().find(|row| &row.path == path))
            .map(|row| row.label.clone());
        let place = [branch, run.task.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let detail = run.detail.clone().or_else(|| run.task.clone());
        let spend = (run.usd > 0.0).then(|| format!("${:.2}", run.usd));
        let open = run.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                card(theme)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(crate::shell::molecules::foxes::fox_badge(&name, profile.and_then(|p| p.portrait.as_ref()), 22.0))
                            .child(div().text_size(px(12.5)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(format!("{agent} · {who}")))
                            .child(crate::shell::glyph_mark(glyph, 12.0, format!("agents-run-{ix}"), theme, cx))
                            .child(div().flex_1())
                            .when_some(spend, |this, spend| {
                                this.child(div().font_features(crate::tokens::fonts::numeric()).text_size(px(11.5)).text_color(theme.muted_foreground).child(spend))
                            }),
                    )
                    .when(!place.is_empty(), |this| {
                        this.child(div().truncate().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(11.5)).text_color(theme.muted_foreground).child(place))
                    })
                    .when_some(detail, |this, detail| {
                        this.child(div().text_size(px(12.5)).text_color(theme.foreground).line_clamp(2).child(detail))
                    })
                    .child(
                        div()
                            .pt_1()
                            .flex()
                            .gap(px(6.0))
                            .when(needs, |this| {
                                let run = open.clone();
                                this.child(pill(("agents-answer", ix), t!("panel.answer")).on_click(cx.listener(move |this, _, window, cx| this.open_run(&run, window, cx))))
                            })
                            .child({
                                let run = open.clone();
                                pill(("agents-open", ix), t!("common.open")).on_click(cx.listener(move |this, _, window, cx| this.open_run(&run, window, cx)))
                            }),
                    ),
            )
            .into_any_element()
    }

    /// A session's tab, shown: its worktree selected and its tab in front.
    fn open_run(&mut self, run: &RunView, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.tab_sets.iter().find_map(|(path, layout)| {
            layout.order().into_iter().find_map(|pane| {
                let tabs = &layout.pane(pane)?.tabs;
                tabs.iter()
                    .position(|tab| tab.terminal().is_some_and(|view| view.read(cx).session_path() == Some(run.file.as_path())))
                    .map(|ix| (path.clone(), pane, ix))
            })
        });
        match found {
            Some((path, pane, ix)) => {
                self.select_worktree(Some(path), window, cx);
                self.activate_in(pane, ix, window, cx);
            },
            None => {
                if let Some(path) = run.worktree.clone().and_then(|dir| self.row_path(&dir)) {
                    self.select_worktree(Some(path), window, cx);
                }
            },
        }
        cx.notify();
    }

    // Source control.

    fn source_control_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.selected_row().cloned() else {
            return help(t!("panel.select_for_changes").into(), theme).p_4().into_any_element();
        };
        let path = row.path.clone();
        let state = crate::shell::organisms::review_changes::source_control_state(self.right.work.get(&path));
        let work = self.right.work.get(&path).cloned().unwrap_or_default();
        let is_main = row.task.is_none() && row.fox.is_none();
        let totals = self.diff_totals(&path);
        let bot = row.fox.as_deref().map(|fox| {
            let company = self.current_company();
            crate::shell::molecules::foxes::display(company.and_then(|c| c.profile(fox)), fox).to_lowercase()
        });
        let ahead = work.ahead.unwrap_or(0);
        let ahead_line = if is_main {
            t!("panel.own_checkout").to_string()
        } else if work.base.is_empty() {
            "…".to_string()
        } else if ahead == 0 {
            t!("panel.even_with", base = work.base).into()
        } else {
            crate::i18n::count(ahead, "panel.commits_ahead").replace("%{base}", &work.base)
        };
        let branch = div()
            .flex()
            .items_start()
            .gap(px(10.0))
            .child(div().pt(px(2.0)).child(icon(GIT_BRANCH).size(px(15.0)).text_color(theme.muted_foreground)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.0))
                    .line_height(px(20.0))
                    .child(div().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).font_weight(FontWeight::BOLD).text_color(theme.foreground).truncate().child(row.label.clone()))
                    .child(div().text_color(theme.foreground).child(ahead_line)),
            );
        let changes = work.changes.clone();
        let busy = self.right.busy;
        let commit_path = path.clone();
        let ask_path = path.clone();
        let mut body = div()
            .px_3()
            .pb_4()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(card(theme).child(branch))
            .child(div().px_1().pt_1().text_size(px(12.0)).text_color(theme.muted_foreground).child(t!("panel.commit_message")))
            .child(self.right.commit_message.clone())
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        div().flex_1().child(
                            light_pill("sc-commit", if busy { t!("panel.committing").into() } else { t!("panel.commit").into() }, busy || changes.is_empty(), theme)
                                .when(!(busy || changes.is_empty()), |this| {
                                    this.on_click(cx.listener(move |this, _, _, cx| this.commit_work(commit_path.clone(), cx)))
                                }),
                        ),
                    )
                    .when_some(bot.clone().filter(|_| row.task.is_some()), |this, bot| {
                        this.child(
                            div().flex_1().child(
                                Button::new("sc-ask", t!("panel.ask_bot_commit", bot = bot))
                                    .variant(ButtonVariant::Outline)
                                    .rounded_full()
                                    .full_width()
                                    .height(px(40.0))
                                    .disabled(changes.is_empty())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let typed = this.right.commit_message.read(cx).text().trim().to_string();
                                        let text = if typed.is_empty() {
                                            "Please commit your work.".to_string()
                                        } else {
                                            format!("Please commit your work with the message: {typed}")
                                        };
                                        this.post_to_task(&ask_path, text, &t!("panel.asked"), cx);
                                    })),
                            ),
                        )
                    }),
            )
            .when_some(self.right.error.clone(), |this, error| this.child(help(error, theme).text_color(brand::apricot())))
            .when_some(self.right.notice.clone(), |this, notice| this.child(help(notice, theme)))
            .child(group_name(t!("panel.changes_count", count = changes.len()).into(), theme));
        {
            use crate::shell::organisms::diff_view::DiffState;
            match &state {
                // Never a false "Nothing uncommitted" while the first read is on its way.
                DiffState::Loading => {
                    body = body.child(crate::shell::pages::onboarding::probed(
                        "sc-reading",
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 12.0, "sc-reading", theme, cx))
                                    .child(help(t!("panel.reading_changes").into(), theme)),
                            )
                            .child(crate::shell::atoms::waiting::placeholder("sc-reading", &[(0.9, 12.0), (0.7, 12.0), (0.8, 12.0)], 10.0, cx)),
                    ));
                },
                DiffState::Error(error) => {
                    body = body.child(crate::shell::pages::onboarding::probed("sc-error", help(t!("panel.changes_unread", error = error).into(), theme).text_color(brand::apricot())));
                },
                DiffState::Stale(error) => {
                    body = body.child(crate::shell::pages::onboarding::probed("sc-stale", help(t!("panel.changes_stale", error = error).into(), theme).text_color(brand::apricot())));
                },
                DiffState::Empty => body = body.child(crate::shell::pages::onboarding::probed("sc-empty", help(t!("panel.nothing_uncommitted").into(), theme))),
                DiffState::Changes => {},
            }
        }
        let shown_file = self.active_tab().and_then(|tab| match &tab.tab {
            crate::tabs::Tab::Diff(view) => view.read(cx).files().first().map(|_| view.read(cx).title()),
            _ => None,
        });
        for (ix, (letter, file)) in changes.iter().enumerate() {
            let color = crate::shell::organisms::files_panel::letter_color(*letter).unwrap_or(theme.foreground);
            let name = file.rsplit('/').next().unwrap_or(file);
            let on = shown_file.as_deref() == Some(&format!("{name} · diff"));
            let open = (path.clone(), file.clone());
            body = body.child(
                div()
                    .id(("sc-change", ix))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(28.0))
                    .pr(px(6.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                    .text_size(px(12.5))
                    .text_color(color)
                    .when(on, |this| this.bg(rgb(0x232326)))
                    .cursor_pointer()
                    .hover(|this| this.bg(brand::panel_raised()))
                    .child(icon(FILE).size(px(15.0)).text_color(theme.muted_foreground))
                    .child(div().flex_1().min_w_0().truncate().child(file.clone()))
                    .child(letter.to_string())
                    .on_click(cx.listener(move |this, _, window, cx| this.open_diff_tab(open.0.clone(), Some(open.1.clone()), window, cx))),
            );
        }
        if !is_main {
            // An empty base is a reading still on its way: no branch is named until it lands.
            let base = (!work.base.is_empty()).then(|| loomfox_core::task::merge_target(&work.base).to_string());
            let into = base.as_ref().map(|base| t!("panel.into_base", base = base).to_string());
            let (pr_path, merge_path) = (path.clone(), path.clone());
            let pr = self.tasks.prs.get(&path).map(|pr| pr.summary());
            // Land on main when approved: the project's setting, with its switch here too.
            let project = self.current_company().and_then(|company| company.projects.get(row.project).map(|project| (company.path.clone(), project.clone())));
            // Where it lands is the branch you turned it on for, not the task's own base.
            let lands = project.as_ref().and_then(|(_, project)| project.land_on_main.clone());
            // Approved but it couldn't land: why, and Merge and Open pull request as the way on.
            let held = row
                .task
                .as_ref()
                .and_then(|task| task.blocked.as_ref())
                .filter(|blocked| loomfox_core::land::held(blocked))
                .map(|blocked| blocked.reason.clone());
            let secondary = lands.is_some() && held.is_none();
            let action = |id: &'static str, label: SharedString| {
                let button = Button::new(id, label).rounded_full();
                if secondary {
                    button.variant(ButtonVariant::Ghost).size(ButtonSize::Sm)
                } else {
                    button.variant(ButtonVariant::Outline).full_width().height(px(40.0))
                }
            };
            body = body
                .children(into.map(|into| group_name(into, theme)))
                .when_some(lands, |this, target| {
                    this.child(match &held {
                        Some(why) => crate::shell::pages::onboarding::probed_shrink(
                            "sc-land-held",
                            help(why.clone(), theme).flex_1().min_w_0().text_color(brand::apricot()),
                        ),
                        None => crate::shell::pages::onboarding::probed_shrink(
                            "sc-lands",
                            help(t!("panel.lands_on_approve", base = target).into(), theme).flex_1().min_w_0(),
                        ),
                    })
                })
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .when(row.task.is_some(), |this| {
                            // Opening it pushes and calls GitHub for seconds: the button says so.
                            let opening = self.tasks.pr_busy.as_ref() == Some(&path);
                            let label = match (&pr, opening) {
                                (Some(_), _) => t!("panel.pull_request"),
                                (None, true) => t!("panel.opening_pull_request"),
                                (None, false) => t!("panel.open_pull_request"),
                            };
                            let mut button = action("sc-pr", label.into());
                            if opening {
                                button = button.leading(crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 13.0, "sc-pr-busy", theme, cx));
                            }
                            this.child(
                                div().when(!secondary, |this| this.flex_1()).child(
                                    button
                                        .disabled(pr.is_some() || self.tasks.pr_busy.is_some())
                                        .on_click(cx.listener(move |this, _, _, cx| this.open_pull_request(pr_path.clone(), cx))),
                                ),
                            )
                        })
                        .when(row.task.is_some(), |this| {
                            this.child(
                                div().when(!secondary, |this| this.flex_1()).child(
                                    action("sc-merge", t!("panel.merge").into())
                                        .on_click(cx.listener(move |this, _, _, cx| this.merge_as_read(merge_path.clone(), cx))),
                                ),
                            )
                        }),
                )
                .when_some(pr, |this, pr| this.child(help(pr, theme)))
                .when(!secondary, |this| {
                    this.child(help(match &base {
                        Some(base) => t!("panel.merge_help_base", base = base).into(),
                        None => t!("panel.merge_help").into(),
                    }, theme))
                })
                .when_some(project.filter(|_| row.task.is_some()), |this, (company, project)| {
                    let id = project.id.clone();
                    this.child(div().px_1().pt_2().child(crate::shell::pages::onboarding::probed(
                        "sc-land",
                        Switch::new("sc-land", project.land_on_main.is_some()).label(t!("panel.land_switch")).on_toggle(cx.listener(
                            move |this, on: &bool, _, cx| {
                                this.right.error = loomfox_core::project::set_land_on_main(&company, &id, *on).err();
                                this.reload(cx);
                                cx.notify();
                            },
                        )),
                    )))
                });
        }
        let right = totals.map(|(added, removed)| format!("+{added} −{removed}"));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(section_head(&t!("panel.source_control"), right, theme))
            .child(ScrollArea::new("sc-scroll").flex_1().min_h_0().child(body))
            .into_any_element()
    }

    // Checks.

    fn checks_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.selected_row().cloned() else {
            return help(t!("panel.select_for_checks").into(), theme).p_4().into_any_element();
        };
        let path: PathBuf = row.path.clone();
        let configured = self.configured_checks(&path);
        let states = self.right.checks.get(&path).cloned().unwrap_or_default();
        let state_of = |name: &str| states.iter().find(|(check, _)| check.name == name).map(|(_, state)| state.clone());
        let passed = states.iter().filter(|(_, state)| matches!(state, CheckState::Done(outcome) if outcome.passed)).count();
        let ran = states.iter().any(|(_, state)| matches!(state, CheckState::Done(_)));
        let right = (ran && !configured.is_empty()).then(|| t!("panel.checks_passed", passed = passed, total = configured.len()).into());
        let running = states.iter().any(|(_, state)| *state == CheckState::Running);
        let mut body = div().px_3().pb_4().flex().flex_col().gap(px(8.0));
        if configured.is_empty() {
            body = body
                .child(group_name(t!("panel.no_checks").into(), theme))
                .child(help(t!("panel.no_checks_help").into(), theme));
        }
        for (ix, check) in configured.iter().enumerate() {
            let state = state_of(&check.name);
            let line = match &state {
                Some(state) => check_line(check, state),
                None => check.command.clone(),
            };
            let badge = match &state {
                Some(state) => {
                    let (glyph, word) = check_glyph(state);
                    crate::shell::molecules::task_state::glyph_badge(glyph, word, format!("check-{ix}"), theme, cx)
                },
                None => crate::shell::molecules::task_state::glyph_badge(Glyph::Queued, t!("panel.not_run"), format!("check-{ix}"), theme, cx),
            };
            body = body.child(
                card(theme).flex().items_center().gap(px(10.0)).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .gap(px(6.0))
                        .text_size(px(12.5))
                        .child(div().flex_none().line_height(px(17.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(check.title()))
                        .child(div().flex_1().min_w_0().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(11.5)).line_height(px(17.0)).text_color(theme.foreground).line_clamp(2).child(line)),
                )
                .child(badge),
            );
        }
        if !configured.is_empty() {
            let run_path = path.clone();
            let trusted = self.work_trusted(&path);
            body = body
                .child(
                    div().pt_1().flex().child(
                        pill("checks-run", if running { t!("panel.running_dots") } else if ran { t!("panel.run_again") } else { t!("panel.run_checks") })
                            .disabled(running)
                            .on_click(cx.listener(move |this, _, _, cx| this.maybe_run_checks(&run_path, true, cx))),
                    ),
                )
                .child(group_name(t!("panel.run_every_change").into(), theme))
                .child(help(
                    if trusted {
                        t!("panel.checks_set_trusted").to_string()
                    } else {
                        t!("panel.checks_set_untrusted").to_string()
                    },
                    theme,
                ));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(section_head(&t!("panel.checks"), right, theme))
            .child(ScrollArea::new("checks-scroll").flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn work_trusted(&self, path: &Path) -> bool {
        let Some(company) = self.current_company() else { return false };
        let Some(row) = company.rows.iter().find(|row| row.path == path) else { return false };
        company.projects.get(row.project).and_then(|project| project.repo.as_ref()).is_some_and(|repo| loomfox_core::git::trusted(repo))
    }
}
