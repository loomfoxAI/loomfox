//! Settings › Globes: every globe on this Mac with its folder, size and when it was last opened;
//! renaming one, showing it in Finder, opening it, and moving one to the Trash; and which globe
//! a launch opens.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_core::cleanup::{dir_size, human_bytes};
use loomfox_core::globe_new;

use crate::data::{self, GlobeView};
use crate::shell::Shell;
use crate::shell::atoms::starburst::starburst;
use crate::shell::organisms::tasks::error_box;
use crate::shell::pages::onboarding::{pill_button, probed};
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, ELLIPSIS, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::{Align, Side};
use crate::ui_state::LaunchGlobe;

/// The page's state.
pub(in crate::shell) struct GlobeSettings {
    /// Sizes on disk by account, once measured.
    pub sizes: HashMap<String, u64>,
    pub measuring: bool,
    /// The globe being renamed, and its field.
    pub renaming: Option<String>,
    pub rename: Entity<TextInput>,
    /// The globe whose ··· menu is open.
    pub menu: Option<String>,
    /// The globe Move to Trash… asks about.
    pub trash: Option<String>,
    /// "Always open" 's globe menu.
    pub pick_open: bool,
    pub error: Option<String>,
}

impl GlobeSettings {
    pub fn new(rename: Entity<TextInput>) -> Self {
        Self { sizes: HashMap::new(), measuring: false, renaming: None, rename, menu: None, trash: None, pick_open: false, error: None }
    }
}

/// The table's columns: globe, folder, size, last opened, buttons.
const COLUMNS: [f32; 5] = [2.0, 1.1, 0.7, 0.9, 2.1];

/// A table cell `ix` wide, as CSS grid's `fr`: grown and shrunk by its weight from nothing. The
/// buttons' cell keeps their width at least, so they never spill over the cells before it.
fn column(ix: usize) -> gpui::Div {
    let cell = div().flex_grow(COLUMNS[ix]).flex_shrink(COLUMNS[ix]).flex_basis(px(0.0)).whitespace_nowrap();
    if ix == COLUMNS.len() - 1 { cell.min_w(px(ACTIONS_WIDTH)) } else { cell.min_w_0() }
}

/// What Rename, Show in Finder and ··· need side by side.
const ACTIONS_WIDTH: f32 = 236.0;

/// When a globe was last opened, by calendar day on this Mac's clock: "Today", "Yesterday",
/// "3 days ago", or "Never".
pub(in crate::shell) fn opened_text(then: Option<u64>, now: u64, offset: i64) -> String {
    let Some(then) = then else { return "Never".into() };
    let day = |secs: u64| (secs as i64 + offset).div_euclid(86_400);
    match day(now) - day(then) {
        ..=0 => "Today".into(),
        1 => "Yesterday".into(),
        days => format!("{days} days ago"),
    }
}

impl Shell {
    /// On opening the page: the globes read again, and their sizes measured off the UI thread
    /// (the last sizes stay shown meanwhile).
    pub(in crate::shell) fn open_globe_settings(&mut self, cx: &mut Context<Self>) {
        self.reload_globes();
        self.globe_settings.error = None;
        self.globe_settings.menu = None;
        self.globe_settings.renaming = None;
        self.measure_globes(cx);
    }

    fn measure_globes(&mut self, cx: &mut Context<Self>) {
        if self.globe_settings.measuring {
            return;
        }
        let folders: Vec<(String, PathBuf)> = self.globes.iter().map(|globe| (globe.account.clone(), globe.path.clone())).collect();
        self.globe_settings.measuring = true;
        let task = cx.background_executor().spawn(async move {
            folders.into_iter().map(|(account, path)| (account, dir_size(&path))).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let sizes = task.await;
            let _ = this.update(cx, |this, cx| {
                this.globe_settings.measuring = false;
                this.globe_settings.sizes.extend(sizes);
                cx.notify();
            });
        })
        .detach();
    }

    fn start_globe_rename(&mut self, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(globe) = self.globes.iter().find(|globe| globe.account == account) else { return };
        let name = globe.name.clone();
        self.globe_settings.renaming = Some(account.to_string());
        self.globe_settings.error = None;
        let input = self.globe_settings.rename.clone();
        input.update(cx, |input, cx| {
            input.set_text(name, window, cx);
            input.select_all(window, cx);
        });
        let handle = gpui::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn cancel_globe_rename(&mut self, cx: &mut Context<Self>) {
        self.globe_settings.renaming = None;
        self.globe_settings.error = None;
        cx.notify();
    }

    /// Saves the new name: only `name` in `globe.toml` changes.
    pub(in crate::shell) fn save_globe_rename(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.globe_settings.renaming.clone() else { return };
        let Some(globe) = self.globes.iter().find(|globe| globe.account == account) else { return };
        let name = self.globe_settings.rename.read(cx).text().to_string();
        match globe_new::rename(&globe.path, &name) {
            Ok(()) => {
                self.globe_settings.renaming = None;
                self.globe_settings.error = None;
                self.reload_globes();
            },
            Err(error) => self.globe_settings.error = Some(error),
        }
        cx.notify();
    }

    fn reveal_globe(&mut self, account: &str) {
        let Some(globe) = self.globes.iter().find(|globe| globe.account == account) else { return };
        if cfg!(feature = "screenshot") {
            eprintln!("loomfox: would show {} in Finder", globe.path.display());
        } else {
            crate::shell::organisms::projects::reveal(&globe.path);
        }
    }

    /// Moves globe `account` to the Trash: its tabs' programs and the host's sessions in its
    /// folders end first, then the folder goes to the Trash (never deleted), and the list, the
    /// switcher and its ⌥⌘1–9 follow.
    fn trash_globe(&mut self, account: &str, cx: &mut Context<Self>) {
        self.globe_settings.trash = None;
        let Some(root) = self.root.clone() else { return };
        let trash = match loomfox_core::project::trash_dir() {
            // Checks never reach the user's Trash.
            Some(_) if cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_TRASH_DIR").is_none() => {
                self.globe_settings.error = Some("Set LOOMFOX_TRASH_DIR to move files in a check build.".into());
                cx.notify();
                return;
            },
            Some(dir) => dir,
            None => {
                self.globe_settings.error = Some("No Trash folder: HOME isn't set.".into());
                cx.notify();
                return;
            },
        };
        let active = data::active_account();
        if active.as_deref() == Some(account) {
            self.globe_settings.error = Some("Switch to another globe first.".into());
            cx.notify();
            return;
        }
        if self.globes.len() < 2 {
            self.globe_settings.error = Some("Loomfox needs at least one globe.".into());
            cx.notify();
            return;
        }
        let Some(globe) = self.globes.iter().find(|globe| globe.account == account).cloned() else { return };
        // Its tabs run in its folders, and in the code folders of its projects kept elsewhere.
        let mut roots = vec![globe.path.clone()];
        roots.extend(
            data::load_globe(Some(root.clone()), Some(account))
                .into_iter()
                .flat_map(|company| company.projects.into_iter().filter_map(|project| project.external)),
        );
        let paths: Vec<PathBuf> =
            self.tab_sets.keys().filter(|path| roots.iter().any(|root| path.starts_with(root))).cloned().collect();
        for path in paths {
            if let Some(set) = self.tab_sets.remove(&path) {
                for tab in set.panes.into_values().flat_map(|pane| pane.tabs) {
                    if let Some(view) = tab.terminal() {
                        view.update(cx, |view, _| view.close());
                    }
                }
            }
        }
        end_sessions_under(roots, cx);
        match globe_new::trash(&root, account, active.as_deref(), &trash) {
            Ok(moved) => {
                eprintln!("loomfox: moved globe {account} to {}", moved.display());
                self.globe_settings.sizes.remove(account);
                self.projects.state.globes.opened.remove(account);
                if self.projects.state.globes.launch == LaunchGlobe::Always(account.to_string()) {
                    self.projects.state.globes.launch = LaunchGlobe::Last;
                }
                self.projects.state.save();
                self.globe_settings.error = None;
                self.reload_globes();
            },
            Err(error) => self.globe_settings.error = Some(error),
        }
        cx.notify();
    }

    fn set_launch_globe(&mut self, launch: LaunchGlobe, cx: &mut Context<Self>) {
        self.projects.state.globes.launch = launch;
        self.projects.state.save();
        self.globe_settings.pick_open = false;
        cx.notify();
    }

    /// The page, under Settings' heading.
    pub(in crate::shell) fn globes_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .items_start()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Globes"))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(format!(
                        "Each globe is a folder in {}/ with its own companies, bots, skills, memories and connectors. \
                         Nothing is shared between them.",
                        self.globes_folder_text()
                    ))),
            )
            .child(probed(
                "gs-new",
                pill_button("gs-new", "New globe".into(), false, cx.listener(|this, _, window, cx| this.open_new_globe(window, cx))),
            ));
        let head = div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .pb_2()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(column(0).child("Globe"))
            .child(column(1).child("Folder"))
            .child(column(2).child("Size"))
            .child(column(3).child("Last opened"))
            .child(column(4));
        let active = data::active_account();
        let now = loomfox_core::time::now_secs();
        let offset = loomfox_core::time::local_offset(now);
        let rows: Vec<AnyElement> = self
            .globes
            .iter()
            .enumerate()
            .map(|(ix, globe)| self.globe_settings_row(ix, globe, active.as_deref() == Some(&globe.account), now, offset, theme, cx))
            .collect();
        let table = div()
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .pt_2()
            .child(head)
            .child(div().flex().flex_col().on_children_prepainted(|bounds, _, _| crate::probe::record_all("gs-row-", &bounds)).children(rows));
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(header)
            .children(self.globe_settings.error.clone().map(|error| error_box(error, theme)))
            .child(table)
            .child(self.launch_section(theme, cx))
            .child(self.trash_globe_dialog(theme, cx))
            .into_any_element()
    }

    /// `~/loomfox/globes`, as the page says it.
    fn globes_folder_text(&self) -> String {
        let root = self.root.clone().unwrap_or_else(|| PathBuf::from("~/loomfox"));
        crate::shell::display_path(&root.join("globes"))
    }

    #[allow(clippy::too_many_arguments)]
    fn globe_settings_row(
        &self,
        ix: usize,
        globe: &GlobeView,
        active: bool,
        now: u64,
        offset: i64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let account = globe.account.clone();
        let renaming = self.globe_settings.renaming.as_deref() == Some(globe.account.as_str());
        let chip = active.then(|| {
            div()
                .flex_none()
                .px(px(6.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(brand::fox_orange().opacity(0.15))
                .text_color(brand::fox_orange())
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .child("Open now")
        });
        let name = if renaming {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(28.0))
                        .px_2()
                        .flex()
                        .items_center()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(brand::fox_orange())
                        .bg(theme.background)
                        .child(div().flex_1().min_w_0().child(self.globe_settings.rename.clone())),
                )
                .on_children_prepainted(|bounds, _, _| {
                    if let Some(bounds) = bounds.first() {
                        crate::probe::record("gs-rename-field", *bounds);
                    }
                })
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(globe.name.clone()))
                .children(chip)
                .into_any_element()
        };
        let size = self.globe_settings.sizes.get(&globe.account).map(|bytes| human_bytes(*bytes)).unwrap_or_else(|| "…".into());
        let opened = opened_text(self.projects.state.globes.opened.get(&globe.account).copied(), now, offset);
        let buttons = if renaming {
            div()
                .flex()
                .justify_end()
                .gap_1()
                .child(probed(
                    "gs-rename-save",
                    Button::new("gs-rename-save", "Save")
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|this, _, _, cx| this.save_globe_rename(cx))),
                ))
                .child(probed(
                    "gs-rename-cancel",
                    Button::new("gs-rename-cancel", "Cancel")
                        .size(ButtonSize::Sm)
                        .variant(ButtonVariant::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_globe_rename(cx))),
                ))
                .into_any_element()
        } else {
            let menu_open = self.globe_settings.menu.as_deref() == Some(globe.account.as_str());
            let more = Button::new(SharedString::from(format!("gs-more-{ix}")), "")
                .size(ButtonSize::Sm)
                .variant(ButtonVariant::Ghost)
                .icon_only()
                .leading(icon(ELLIPSIS).size(px(16.0)).text_color(theme.muted_foreground));
            let menu = DropdownMenu::new(SharedString::from(format!("gs-menu-{ix}")), menu_open)
                .side(Side::Bottom)
                .align(Align::End)
                .width(px(220.0))
                .trigger(probed(format!("gs-more-{ix}"), more))
                .on_open_change(cx.listener({
                    let account = account.clone();
                    move |this, open: &bool, _, cx| {
                        this.globe_settings.menu = open.then(|| account.clone());
                        cx.notify();
                    }
                }))
                .item(MenuItem::new("Open this globe").disabled(active).on_select(cx.listener({
                    let account = account.clone();
                    move |this, _, window, cx| {
                        this.globe_settings.menu = None;
                        let _ = this.switch_globe(&account, window, cx);
                    }
                })))
                .separator()
                .item(
                    MenuItem::new("Move to Trash…")
                        .destructive(!active)
                        .disabled(active || self.globes.len() < 2)
                        .on_select(cx.listener({
                            let account = account.clone();
                            move |this, _, _, cx| {
                                this.globe_settings.menu = None;
                                this.globe_settings.trash = Some(account.clone());
                                cx.notify();
                            }
                        })),
                );
            let menu = if active { menu.label("Switch to another globe first") } else { menu };
            div()
                .flex()
                .justify_end()
                .items_center()
                .gap_1()
                .child(probed(
                    format!("gs-rename-{ix}"),
                    Button::new(SharedString::from(format!("gs-rename-{ix}")), "Rename")
                        .size(ButtonSize::Sm)
                        .variant(ButtonVariant::Outline)
                        .on_click(cx.listener({
                            let account = account.clone();
                            move |this, _, window, cx| this.start_globe_rename(&account, window, cx)
                        })),
                ))
                .child(probed(
                    format!("gs-finder-{ix}"),
                    Button::new(SharedString::from(format!("gs-finder-{ix}")), "Show in Finder")
                        .size(ButtonSize::Sm)
                        .variant(ButtonVariant::Outline)
                        .on_click(cx.listener({
                            let account = account.clone();
                            move |this, _, _, _| this.reveal_globe(&account)
                        })),
                ))
                .child(menu)
                .into_any_element()
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_3()
            .when(ix > 0, |this| this.border_t_1().border_color(theme.border))
            .text_sm()
            .child(
                column(0).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(starburst(globe.hue, 32.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(name)
                                .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(globe.meta())),
                        ),
                ),
            )
            .child(
                column(1)
                    .truncate()
                    .text_xs()
                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                    .text_color(theme.muted_foreground)
                    .child(format!("globes/{}", globe.account)),
            )
            .child(column(2).truncate().text_color(theme.muted_foreground).child(size))
            .child(column(3).truncate().text_color(theme.muted_foreground).child(opened))
            .child(column(4).child(buttons))
            .into_any_element()
    }

    /// When Loomfox opens: the last globe, always one, or ask.
    fn launch_section(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let launch = self.projects.state.globes.launch.clone();
        let radio = |on: bool| {
            div()
                .flex_none()
                .size(px(16.0))
                .rounded_full()
                .border_1()
                .border_color(if on { brand::fox_orange() } else { theme.border })
                .flex()
                .items_center()
                .justify_center()
                .when(on, |this| this.child(div().size(px(8.0)).rounded_full().bg(brand::fox_orange())))
        };
        let row = |id: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_3()
                .py_2()
                .cursor_pointer()
                .child(radio(on))
        };
        let always_account = match &launch {
            LaunchGlobe::Always(account) => Some(account.clone()),
            _ => None,
        };
        let pick = always_account
            .clone()
            .filter(|account| self.globes.iter().any(|globe| globe.account == *account))
            .or_else(data::active_account)
            .or_else(|| self.globes.first().map(|globe| globe.account.clone()))
            .unwrap_or_default();
        let pick_name = self.globes.iter().find(|globe| globe.account == pick).map(|globe| globe.name.clone()).unwrap_or_default();
        let chip = div()
            .id("gs-launch-pick")
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py(px(3.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .cursor_pointer()
            .child(self.globes.iter().find(|globe| globe.account == pick).map(|globe| starburst(globe.hue, 16.0)).unwrap_or_else(|| div().into_any_element()))
            .child(pick_name)
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut picker = DropdownMenu::new("gs-launch-menu", self.globe_settings.pick_open)
            .side(Side::Bottom)
            .width(px(220.0))
            .trigger(probed("gs-launch-pick", chip))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.globe_settings.pick_open = *open;
                cx.notify();
            }));
        for globe in &self.globes {
            let account = globe.account.clone();
            picker = picker.item(MenuItem::new(globe.name.clone()).checked(always_account.as_deref() == Some(account.as_str())).on_select(
                cx.listener(move |this, _, _, cx| this.set_launch_globe(LaunchGlobe::Always(account.clone()), cx)),
            ));
        }
        let always = {
            let pick = pick.clone();
            row("gs-launch-1", always_account.is_some())
                .child("Always open")
                .on_click(cx.listener(move |this, _, _, cx| this.set_launch_globe(LaunchGlobe::Always(pick.clone()), cx)))
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("When Loomfox opens"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().flex().child(probed(
                        "gs-launch-last",
                        row("gs-launch-0", launch == LaunchGlobe::Last)
                            .child("Open the globe I used last")
                            .on_click(cx.listener(|this, _, _, cx| this.set_launch_globe(LaunchGlobe::Last, cx))),
                    )))
                    .child(div().flex().items_center().gap_2().child(probed("gs-launch-always", always)).child(picker))
                    .child(div().flex().child(probed(
                        "gs-launch-ask",
                        row("gs-launch-2", launch == LaunchGlobe::Ask)
                            .child("Ask me which globe")
                            .on_click(cx.listener(|this, _, _, cx| this.set_launch_globe(LaunchGlobe::Ask, cx))),
                    ))),
            )
            .into_any_element()
    }

    fn trash_globe_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let account = self.globe_settings.trash.clone();
        let name = account
            .as_deref()
            .and_then(|account| self.globes.iter().find(|globe| globe.account == account))
            .map(|globe| globe.name.clone())
            .unwrap_or_default();
        let folder = account.as_deref().map(|account| format!("globes/{account}")).unwrap_or_default();
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child("Loomfox stops its running agents, closes its terminals, and moves the folder to the Trash, so you can still get it back.")
            .child(div().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(folder));
        let footer = div()
            .flex()
            .gap_2()
            .child(probed(
                "gs-trash-cancel",
                Button::new("gs-trash-cancel", "Cancel").variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| {
                    this.globe_settings.trash = None;
                    cx.notify();
                })),
            ))
            .child(probed(
                "gs-trash-confirm",
                Button::new("gs-trash-confirm", "Move to Trash").variant(ButtonVariant::Destructive).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(account) = this.globe_settings.trash.clone() {
                            this.trash_globe(&account, cx);
                        }
                    },
                )),
            ));
        Dialog::new("gs-trash", account.is_some())
            .width(px(460.0))
            .title(format!("Move {name} to the Trash?"))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.globe_settings.trash = None;
                    cx.notify();
                }
            }))
            .child(body)
            .footer(footer)
            .into_any_element()
    }
}

/// Ends the session host's sessions working in, or recording into, any of `roots`, off the UI
/// thread. A session that already ended is fine.
fn end_sessions_under(roots: Vec<PathBuf>, cx: &mut Context<Shell>) {
    let Some(host) = crate::host::shared() else { return };
    cx.background_executor()
        .spawn(async move {
            let Ok(sessions) = host.list() else { return };
            for info in sessions {
                let under = ["worktree", "session"].iter().any(|key| {
                    info.meta[*key].as_str().is_some_and(|path| roots.iter().any(|root| std::path::Path::new(path).starts_with(root)))
                });
                if info.exited.is_none() && under {
                    let _ = host.kill_session(info.id);
                }
            }
        })
        .detach();
}

#[cfg(test)]
mod tests {
    #[test]
    fn last_opened_reads_by_calendar_day() {
        const DAY: u64 = 86_400;
        let now = 1_700_000_000 - 1_700_000_000 % DAY + 10 * 3_600; // 10:00 UTC
        assert_eq!(super::opened_text(None, now, 0), "Never");
        assert_eq!(super::opened_text(Some(now - 9 * 3_600), now, 0), "Today");
        assert_eq!(super::opened_text(Some(now - 11 * 3_600), now, 0), "Yesterday");
        assert_eq!(super::opened_text(Some(now - 3 * DAY), now, 0), "3 days ago");
        // Two hours ahead of UTC, 23:00 UTC yesterday was already 01:00 today here.
        assert_eq!(super::opened_text(Some(now - 11 * 3_600), now, 2 * 3_600), "Today");
        assert_eq!(super::opened_text(Some(now + 60), now, 0), "Today");
    }
}
