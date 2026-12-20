//! Code mode's frame: the top bar with the mode switcher, the company rail, the sidebar, the main
//! column and the right panel, and what a mode or an empty main area shows instead.


use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Stateful, Window, div, prelude::*, px};
use loomfox_core::WorktreeKind;

use crate::data::WorktreeRow;

use crate::shell::organisms::terminal_view::Launch;
use crate::shell::{
    MODES, RAIL, Shell, profile_target,
};
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_RIGHT, PLUS, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::kbd::Kbd;
use crate::ui::scroll_area::ScrollArea;
use crate::ui::tooltip::Tooltip;

/// Code mode's top bar, as its boards draw it (Companies' stays at [`TOP_BAR`]).
const CODE_TOP_BAR: f32 = 48.0;

pub(in crate::shell) fn empty_state(title: &str, line: &str, theme: &Theme) -> Div {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .bg(theme.background)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
        .child(div().text_xs().text_color(theme.muted_foreground).child(line.to_string()))
}

// Top bar and modes.
impl Shell {
    /// One bar for every mode (the Code and Market boards' bar): a segmented pill with the
    /// current mode in fox orange, and on the right Search ⌘K beside the wordmark. Its height
    /// and look never change as you switch modes.
    pub(in crate::shell) fn top_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        self.code_top_bar(theme, cx)
    }

    fn code_top_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        // The mode switcher: a segmented pill, the current mode filled in fox orange.
        let modes = MODES.iter().enumerate().map(|(ix, mode)| {
            let on = ix == self.mode;
            crate::shell::pages::onboarding::probed(format!("mode-{ix}"), div()
                .id(("mode", ix))
                .px(px(16.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(on, |this| this.bg(brand::fox_orange()).text_color(gpui::rgb(0x1a1410)))
                .when(!on, |this| {
                    this.text_color(theme.muted_foreground).hover(|style| style.text_color(theme.foreground))
                })
                .on_click(cx.listener(move |this, _, window, cx| this.set_mode(ix, window, cx)))
                .child(t!(*mode)))
        });
        let switcher = div()
            .flex()
            .gap(px(2.0))
            .p(px(3.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(gpui::rgb(0x161618))
            .children(modes);
        div()
            .flex_none()
            .h(px(CODE_TOP_BAR))
            .flex()
            .items_center()
            .justify_center()
            .relative()
            .border_b_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(crate::shell::pages::onboarding::probed("top-modes", switcher))
            // Search ⌘K, then the wordmark.
            .child(
                div()
                    .absolute()
                    .right(px(16.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .id("top-search")
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|this| this.text_color(theme.foreground))
                            .child(t!("common.search"))
                            .child(Kbd::new("⌘K"))
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::app_menu::Search), cx)),
                    )
                    .child(self.top_bell(theme, cx))
                    .child(div().text_size(px(14.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child("loomfox")),
            )
    }
}

// Company rail and worktree sidebar.
impl Shell {
    pub(in crate::shell) fn rail(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let buttons = self.companies.iter().enumerate().map(|(ix, company)| {
            let selected = ix == self.company;
            let button = div()
                .id(("company", ix))
                .size(px(40.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.0))
                .border_2()
                .border_color(if selected { brand::fox_orange() } else { gpui::transparent_black() })
                .cursor_pointer()
                .child(crate::shell::molecules::project_tile::company_tile(company, 32.0))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_company(ix, window, cx);
                    cx.notify();
                }));
            Tooltip::new(("company-tip", ix), company.name.clone()).trigger(button)
        }).collect::<Vec<_>>();
        div()
            .flex_none()
            .w(px(RAIL))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_3()
            .bg(theme.background)
            .border_r_1()
            .border_color(theme.border)
            .child(self.globe_button(theme, cx))
            .child(crate::shell::organisms::globes::rail_divider(theme))
            .when(!self.companies.is_empty(), |this| this.child(self.company_search_button(theme, cx)))
            // The tiles scroll when there are more than fit; the search and + stay put.
            .child(
                ScrollArea::new("rail-companies")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .scrollbar(false)
                    .child(div().w_full().flex().flex_col().items_center().gap_2().children(buttons)),
            )
            .child(
                Tooltip::new("add-company-tip", t!("rail.new_company")).trigger(
                    Button::new("add-company", "")
                        .variant(ButtonVariant::Ghost)
                        .icon_only()
                        .leading(icon(PLUS).text_color(theme.muted_foreground))
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::app_menu::NewCompany), cx)),
                ),
            )
    }

    /// The left panel: see `organisms/code_sidebar.rs`.
    pub(in crate::shell) fn sidebar(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        self.code_left_panel(theme, cx)
    }

}

// Main column: header, session tabs, terminal.
impl Shell {
    /// Add project: what to do first in a company with no projects; opens the add-project menu.
    pub(in crate::shell) fn first_project_actions(&self, place: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let probe = format!("{place}-add-project");
        div()
            .flex()
            .pt_1()
            .child(crate::shell::pages::onboarding::probed(
                probe.clone(),
                Button::new(SharedString::from(probe), t!("common.add_project"))
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.projects.add_open = true;
                        cx.notify();
                    })),
            ))
            .into_any_element()
    }

    pub(in crate::shell) fn main(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        if self.company_view().is_some_and(|company| company.projects.is_empty()) {
            return div().flex_1().min_w_0().h_full().flex().flex_col().child(self.add_first_project(theme, cx));
        }
        let Some(row) = self.selected_row() else {
            return div().flex_1().min_w_0().h_full().flex().flex_col().child(empty_state(
                &t!("main.no_code_projects"),
                &t!("main.no_code_projects_line"),
                theme,
            ));
        };
        let row = row.clone();
        let header = self.worktree_header(&row, theme, cx);

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .when_some(self.co.launch_refused.clone(), |this, refusal| {
                this.child(
                    div()
                        .px_3()
                        .py_1p5()
                        .text_sm()
                        .text_color(brand::apricot())
                        .border_b_1()
                        .border_color(theme.border)
                        .child(refusal),
                )
            })
            // Review changes takes the tabs' place while it is on (organisms::review_changes).
            .child(div().flex_1().min_h_0().flex().child(match self.review_body(&row.path) {
                Some(review) => review,
                None => self.panes_view(theme, cx).into_any_element(),
            }))
    }

    pub(in crate::shell) fn new_tab(&mut self, launch: Launch, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        if let Some(path) = self.selected.clone() {
            let fox = self.selected_row().and_then(|row| row.fox.clone());
            self.open_tab(&path, launch, fox, cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }
}

/// What the header says when a row's own folder isn't there: what a merge left ("Merged into
/// main · 1a2b3c4"), nothing for a task not started, else that the folder is missing and,
/// while tabs are open, where they run instead. Matches [`Shell::cwd`] on where tabs run.
pub(in crate::shell) fn folder_note(row: &WorktreeRow, project_there: bool, tabs: usize) -> Option<String> {
    if row.exists {
        return None;
    }
    if let Some(task) = &row.task {
        if let Some(commit) = &task.merged {
            let base = task.base.as_deref().map(loomfox_core::task::merge_target).map(str::to_string).unwrap_or_else(|| t!("diff.its_base").into_owned());
            let short: String = commit.chars().take(7).collect();
            return Some(t!("main.merged_into", base = base, commit = short).into_owned());
        }
        if task.status == loomfox_core::task::TaskStatus::Todo && tabs == 0 {
            return None;
        }
    }
    Some(match (tabs, project_there) {
        (0, _) => t!("main.folder_missing").into_owned(),
        (_, true) => t!("main.folder_missing_project").into_owned(),
        (_, false) => t!("main.folder_missing_home").into_owned(),
    })
}

// The worktree header: the bot's face, the branch (or folder), its project and tabs; Review
// changes and Bot profile on the right. Code mode shows no task.
impl Shell {
    pub(in crate::shell) fn worktree_header(&self, row: &WorktreeRow, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let company = self.current_company();
        let profile = row.fox.as_deref().and_then(|fox| company?.profile(fox));
        let project = self.project_of(row).map(|project| project.name.clone()).unwrap_or_default();
        let tabs = self.tab_sets.get(&row.path).map_or(0, |set| set.tabs().count());
        let name = row.fox.as_deref().map(|fox| crate::shell::molecules::foxes::display(profile, fox)).unwrap_or_else(|| self.user_label());
        let portrait = profile.and_then(|p| p.portrait.as_ref());
        let face = match &row.fox {
            Some(_) => crate::shell::molecules::foxes::fox_avatar(&name, portrait, 32.0),
            None => self.user_avatar(32.0, theme),
        };
        // The branch checked out there, else the folder's name.
        let title = self
            .git
            .get(&row.path)
            .and_then(|status| status.branch.clone())
            .unwrap_or_else(|| crate::shell::organisms::code_sidebar::session_place(&row.path, None));
        let mut rest: Vec<String> = Vec::new();
        if !project.is_empty() {
            rest.push(project);
        }
        rest.push(if tabs == 1 { t!("main.tab_count_one").into() } else { t!("main.tab_count_other", count = tabs).into() });
        let rest = rest.join(" · ");
        let project_there = self.project_of(row).is_some_and(|project| project.path.is_dir());
        let detail = folder_note(row, project_there, tabs);
        let meta = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().truncate().child(rest));
        let path = row.path.clone();
        let reviewable = row.exists && row.kind != WorktreeKind::NotGit && row.kind != WorktreeKind::Main;
        // Review changes takes the centre (organisms::review_changes); lit while it does.
        let review = reviewable.then(|| {
            let on = self.review_active(&path);
            let totals = self.diff_totals(&path);
            let path = path.clone();
            header_pill("wt-review", theme)
                .gap_2()
                .when(on, |this| this.bg(theme.accent).border_color(brand::fox_orange()))
                .child(t!("main.review_changes"))
                .when_some(totals, |this, (added, removed)| {
                    this.child(
                        div()
                            .flex()
                            .gap_1p5()
                            .font_features(crate::tokens::fonts::numeric())
                            .text_size(px(12.0))
                            .child(div().text_color(brand::success()).child(format!("+{added}")))
                            .child(div().text_color(brand::failed()).child(format!("−{removed}"))),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_review(path.clone(), window, cx)))
        });
        // The bot's own skills and memories, on the way to its profile.
        let carries = profile
            .map(|p| format!("{} · {}", crate::i18n::count(p.skills.len(), "main.skills"), crate::i18n::count(p.memories.len(), "main.memories")));
        let profile_button = row.fox.clone().map(|fox| {
            let tip: SharedString = match &carries {
                Some(carries) => t!("main.bot_profile_of_carries", name = name, carries = carries).into(),
                None => t!("main.bot_profile_of", name = name).into(),
            };
            let button = header_pill("wt-bot-profile", theme)
                .gap(px(7.0))
                .child(crate::shell::molecules::foxes::fox_badge(&name, portrait, 16.0))
                .child(t!("main.bot_profile"))
                .child(icon(CHEVRON_RIGHT).size(px(14.0)).text_color(theme.muted_foreground))
                .on_click(cx.listener(move |this, _, window, cx| this.open_profile(fox.clone(), window, cx)));
            Tooltip::new("wt-bot-profile-tip", tip).trigger(button)
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px(px(22.0))
                    .py(px(14.0))
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("wt-head-", &bounds))
                    .child(profile_target("wt-face", row.fox.clone(), face, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(brand::done())
                                    .child(title),
                            )
                            .child(meta),
                    )
                    .when_some(detail, |this, note| {
                        this.child(div().flex_none().text_xs().text_color(brand::apricot()).child(note))
                    })
                    .child(div().flex_none().flex().gap_2().children(review.map(|pill| crate::shell::pages::onboarding::probed("wt-review", pill))).children(profile_button)),
            )
            .when_some(self.tasks.error.clone(), |this, error| {
                this.child(div().px(px(22.0)).pb_2().child(crate::shell::organisms::tasks::error_box(error, theme)))
            })
    }
}

/// The header's outlined pill button, after the boards' `.btn`.
fn header_pill(id: &'static str, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(36.0))
        .px(px(14.0))
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(|style| style.bg(brand::panel_raised()))
}

// Right panel: Files, Agents, Source control, Checks (organisms::right_panel).
impl Shell {
    pub(in crate::shell) fn right_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        self.right_panel_view(theme, cx)
    }

    /// The project's repository isn't trusted and the installed git is too old to run there.
    pub(in crate::shell) fn hooks_off_on_old_git(&self, project: usize) -> bool {
        self.current_company().and_then(|company| company.projects.get(project)).is_some_and(|p| p.hooks_off)
            && loomfox_core::git::too_old_for_untrusted()
    }

    pub(in crate::shell) fn footer(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        self.token_footer(theme, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::folder_note;
    use crate::data::{TaskRow, WorktreeRow};
    use loomfox_core::task::TaskStatus;
    use std::path::PathBuf;

    fn row(exists: bool, status: TaskStatus, merged: Option<&str>) -> WorktreeRow {
        WorktreeRow {
            project: 0,
            kind: loomfox_core::WorktreeKind::Linked,
            fox: Some("riley".into()),
            label: "task/1-x".into(),
            path: PathBuf::from("/p/work/1-x"),
            exists,
            task: Some(TaskRow {
                key: "1".into(),
                n: Some(1),
                id: Some("FLD-1".into()),
                goal: None,
                parent: None,
                deps: Vec::new(),
                blocked: None,
                title: "Fix it".into(),
                body: String::new(),
                status,
                agent: None,
                base: Some("origin/main".into()),
                branch: Some("task/1-x".into()),
                ahead: None,
                legacy: false,
                updated: String::new(),
                pr: None,
                merges_on_github: false,
                merged: merged.map(str::to_string),
                archived: false,
                labels: Vec::new(),
            }),
        }
    }

    /// The header never says "folder missing" of a merged task or one not started, and says
    /// where tabs run only while some are open.
    #[test]
    fn the_header_says_merged_not_folder_missing() {
        assert_eq!(folder_note(&row(true, TaskStatus::Review, None), true, 1), None);
        assert_eq!(
            folder_note(&row(false, TaskStatus::Done, Some("1a2b3c4d5e6f")), true, 2).as_deref(),
            Some("Merged into main · 1a2b3c4")
        );
        assert_eq!(folder_note(&row(false, TaskStatus::Todo, None), true, 0), None);
        assert_eq!(folder_note(&row(false, TaskStatus::Review, None), true, 0).as_deref(), Some("folder missing"));
        assert_eq!(
            folder_note(&row(false, TaskStatus::Review, None), true, 1).as_deref(),
            Some("folder missing · running in the project folder")
        );
        assert_eq!(
            folder_note(&row(false, TaskStatus::Doing, None), false, 1).as_deref(),
            Some("folder missing · running in your home folder")
        );
    }
}
