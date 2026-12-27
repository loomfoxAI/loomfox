//! The globe switcher at the top of the rail, and switching globes. One globe is active: the
//! window shows its companies only (see [`crate::data::load`]). Switching keeps every tab and
//! agent of the other globes running; only what the window shows changes.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, Anchor, Bounds, Context, Div, FontWeight, MouseDownEvent, Pixels, Window, anchored, deferred, div, point,
    prelude::*, px,
};

use crate::app_menu;
use crate::data::{self, GlobeView};
use crate::shell::atoms::starburst::starburst;
use crate::shell::templates::companies::Page;
use crate::shell::{Shell, display_path};
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, FOLDER, PLUS, SETTINGS, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::tooltip::Tooltip;

/// The switcher's popover.
#[derive(Default)]
pub(in crate::shell) struct GlobeMenu {
    pub open: bool,
    /// The rail button's bounds, so clicking it toggles instead of closing and reopening.
    pub trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
}

const MENU_WIDTH: f32 = 320.0;

impl Shell {
    /// The active globe's place in `globes`.
    pub(in crate::shell) fn active_globe_ix(&self) -> Option<usize> {
        let active = data::active_account()?;
        self.globes.iter().position(|globe| globe.account == active)
    }

    pub(in crate::shell) fn active_globe(&self) -> Option<&GlobeView> {
        self.active_globe_ix().map(|ix| &self.globes[ix])
    }

    /// Reads the globes' names, hues and counts again (and the active one's hue for the GOD).
    pub(in crate::shell) fn reload_globes(&mut self) {
        self.globes = data::globes(self.root.as_deref());
        let hue = self.active_globe().map(|globe| globe.hue).unwrap_or(0);
        data::set_active_globe(data::active_account(), hue);
    }

    pub(in crate::shell) fn switch_globe_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(account) = self.globes.get(ix).map(|globe| globe.account.clone()) {
            let _ = self.switch_globe(&account, window, cx);
        }
    }

    /// Shows globe `account`: saved as the active one, its companies loaded, its first company
    /// selected. The other globes' tabs and agents keep running.
    ///
    /// The switch is at once: the rail and switcher show the globe and its page says it is
    /// opening, while its companies are read off the UI thread; they fill in when read.
    ///
    /// False when it didn't switch: the globe isn't there (even read again), or a bot's
    /// unsaved changes hold the page.
    pub(in crate::shell) fn switch_globe(&mut self, account: &str, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.globe_menu.open = false;
        if self.bot_blocks(crate::shell::pages::bot_edit::Leave::Globe(account.to_string()), cx) {
            return false;
        }
        self.reset_bot_card(cx);
        // A globe made just now isn't in the list read before it: read the list again.
        if !self.globes.iter().any(|globe| globe.account == account) {
            self.reload_globes();
        }
        let Some(globe) = self.globes.iter().find(|globe| globe.account == account) else { return false };
        data::set_active_globe(Some(account.to_string()), globe.hue);
        // What waited for a read was asked for in the globe being left.
        self.after_load.clear();
        self.projects.state.view.globe = Some(account.to_string());
        self.projects.state.globes.opened.insert(account.to_string(), loomfox_core::time::now_secs());
        self.projects.state.save();
        // Whatever was being read is the other globe's: dropped when it lands.
        self.loads.fence();
        self.companies.clear();
        self.direct_leave_company();
        self.clear_fire_state();
        self.company = 0;
        self.selected = None;
        self.co.page = Page::Home;
        self.globe_loading = Some(account.to_string());
        let (root, numbers) = (self.root.clone(), self.loads.numbers());
        let read = cx.background_spawn(async move {
            let globes = data::globes(root.as_deref());
            let read = crate::shell::loads::Read::now(&numbers, root);
            (globes, read)
        });
        let (account, window) = (account.to_string(), self.window);
        cx.spawn(async move |this, cx| {
            let (globes, read) = read.await;
            let _ = cx.update_window(window, |_, window, cx| this.update(cx, |this, cx| this.globe_read(&account, globes, read, window, cx)));
        })
        .detach();
        cx.notify();
        true
    }

    /// Globe `account`'s companies were read: shown, its first company selected, unless
    /// another globe was switched to meanwhile.
    fn globe_read(&mut self, account: &str, globes: Vec<data::GlobeView>, read: crate::shell::loads::Read, window: &mut Window, cx: &mut Context<Self>) {
        if self.globe_loading.as_deref() != Some(account) {
            return;
        }
        self.globe_loading = None;
        self.globes = globes;
        let hue = self.active_globe().map(|globe| globe.hue).unwrap_or(0);
        data::set_active_globe(data::active_account(), hue);
        // A refresh begun after the switch may have shown them already: that read is as new.
        self.show_read(read, cx);
        if self.companies.is_empty() {
            self.selected = None;
        } else {
            self.select_company(0, window, cx);
        }
        self.run_after_loads(window, cx);
        cx.notify();
    }

    /// Switches to globe `ix` and opens Needs you, on its first company with an approval waiting.
    fn open_globe_needs(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.loads.upcoming();
        let Some(account) = self.globes.get(ix).map(|globe| globe.account.clone()) else { return };
        if !self.switch_globe(&account, window, cx) {
            return;
        }
        // Once the globe's companies are read (queued after the switch: bound to this globe).
        self.wait_for_read(
            wanted,
            None,
            |this, window, cx| {
                let now = loomfox_core::time::now_secs();
                if let Some(company) = this.companies.iter().position(|company| company.home.approvals.iter().any(|item| item.needs_you(now)))
                    && company != this.company
                {
                    this.select_company(company, window, cx);
                }
                this.co.page = Page::Inbox;
                this.co.ny.tab = crate::shell::pages::needs_you::NyTab::Open;
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Approvals waiting on you in the globes the window isn't showing.
    pub(in crate::shell) fn waiting_elsewhere(&self) -> usize {
        let active = self.active_globe_ix();
        self.globes.iter().enumerate().filter(|(ix, _)| Some(*ix) != active).map(|(_, globe)| globe.waiting).sum()
    }

    /// Needs you's line for each other globe with approvals waiting; clicking it (or its Switch)
    /// opens that globe's Needs you. None when nothing waits elsewhere.
    pub(in crate::shell) fn other_globes_waiting(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let active = self.active_globe_ix();
        let rows: Vec<AnyElement> = self
            .globes
            .iter()
            .enumerate()
            .filter(|(ix, _)| Some(*ix) != active)
            .filter_map(|(ix, globe)| {
                let text = globe.waiting_text()?;
                Some(
                    div()
                        .id(("inbox-globe-row", ix))
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.accent))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_globe_needs(ix, window, cx)))
                        .child(starburst(globe.hue, 20.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(globe.name.clone()))
                                .child(div().text_xs().text_color(theme.muted_foreground).child(format!("{text} in this globe"))),
                        )
                        .child(
                            Button::new(("inbox-globe", ix), "Switch")
                                .size(ButtonSize::Sm)
                                .variant(ButtonVariant::Outline)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_globe_needs(ix, window, cx);
                                })),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        if rows.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .rounded_lg()
                .border_1()
                .border_color(brand::fox_orange().opacity(0.4))
                .bg(brand::panel_raised())
                .on_children_prepainted(|bounds, _, _| crate::probe::record_all("inbox-globe-", &bounds))
                .children(rows)
                .into_any_element(),
        )
    }

    /// The globes' folder, in Finder.
    pub(in crate::shell) fn show_globes_in_finder(&mut self, cx: &mut Context<Self>) {
        self.globe_menu.open = false;
        let Some(root) = self.root.clone() else { return };
        let folder = match data::active_account() {
            Some(account) => root.join("globes").join(account),
            None => root.join("globes"),
        };
        if cfg!(feature = "screenshot") {
            eprintln!("loomfox: would show {} in Finder", folder.display());
        } else {
            crate::shell::organisms::projects::reveal(&folder);
        }
        cx.notify();
    }

    /// `~/loomfox/globes/{account}`, as the switcher's footer and the New globe page show it.
    pub(in crate::shell) fn globe_folder_text(&self, account: &str) -> String {
        let root = self.root.clone().unwrap_or_else(|| PathBuf::from("~/loomfox"));
        display_path(&root.join("globes").join(account))
    }

    /// The rail's top: the active globe's starburst, which opens the switcher.
    pub(in crate::shell) fn globe_button(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let trigger = self.globe_menu.trigger.clone();
        let open = self.globe_menu.open;
        let hue = self.active_globe().map(|globe| globe.hue).unwrap_or_else(data::active_hue);
        let name = self.active_globe().map(|globe| globe.name.clone()).unwrap_or_else(|| "Globes".into());
        let elsewhere = self.waiting_elsewhere();
        let name = match elsewhere {
            0 => name,
            1 => format!("{name} · 1 approval waiting in another globe"),
            n => format!("{name} · {n} approvals waiting in other globes"),
        };
        let button = div()
            .id("globe-button")
            .size(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.0))
            .border_2()
            .border_color(if open { theme.foreground.opacity(0.5) } else { gpui::transparent_black() })
            .hover(|style| style.border_color(theme.border))
            .cursor_pointer()
            .child(starburst(hue, 32.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.globe_menu.open = !this.globe_menu.open;
                cx.notify();
            }));
        div()
            .flex_none()
            .relative()
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(bounds) = bounds.first() {
                    crate::probe::record("globe-button", *bounds);
                }
                trigger.set(bounds.first().copied());
            })
            .child(Tooltip::new("globe-button-tip", name).trigger(button))
            .when(elsewhere > 0, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(-2.0))
                        .right(px(-2.0))
                        .size(px(10.0))
                        .rounded_full()
                        .border_2()
                        .border_color(theme.background)
                        .bg(brand::fox_orange()),
                )
            })
            .when(open, |this| {
                this.child(
                    div().absolute().top_0().left_0().child(
                        deferred(
                            anchored()
                                .anchor(Anchor::TopLeft)
                                .offset(point(px(48.0), px(0.0)))
                                .snap_to_window_with_margin(px(8.0))
                                .child(self.globe_popover(theme, cx)),
                        )
                        .with_priority(3),
                    ),
                )
            })
            .into_any_element()
    }

    fn globe_popover(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let trigger = self.globe_menu.trigger.clone();
        let active = self.active_globe_ix();
        let shortcut = |keys: Option<&str>| {
            div()
                .flex_none()
                .text_xs()
                .text_color(theme.muted_foreground)
                .children(keys.map(app_menu::shortcut_text))
        };
        let row = |id: gpui::ElementId| {
            div()
                .id(id)
                .mx_1()
                .px_2()
                .flex()
                .items_center()
                .gap_3()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|style| style.bg(theme.accent))
        };
        let rows = self.globes.iter().enumerate().map(|(ix, globe)| {
            row(("globe-row", ix).into())
                .py(px(6.0))
                .child(starburst(globe.hue, 32.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(globe.name.clone()))
                        .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(globe.meta()))
                        .children(globe.waiting_text().map(|text| div().truncate().text_xs().text_color(brand::fox_orange()).child(text))),
                )
                .child(shortcut(app_menu::switch_globe_keys(ix)))
                .child(div().flex_none().w(px(16.0)).when(active == Some(ix), |this| {
                    this.child(icon(CHECK).size(px(16.0)).text_color(brand::fox_orange()))
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.switch_globe_at(ix, window, cx)))
        });
        let divider = || div().my_1().h(px(1.0)).bg(theme.border);
        let action = |id: &'static str, glyph: &'static [u8], label: &'static str| {
            row(id.into())
                .h(px(32.0))
                .child(div().flex_none().w(px(32.0)).flex().justify_center().child(icon(glyph).size(px(16.0)).text_color(theme.muted_foreground)))
                .child(div().flex_1().child(label))
        };
        let footer = data::active_account().map(|account| {
            div()
                .px_3()
                .pt_1()
                .pb_2()
                .text_xs()
                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                .text_color(theme.muted_foreground)
                .truncate()
                .child(self.globe_folder_text(&account))
        });
        let panel = div()
            .occlude()
            .w(px(MENU_WIDTH))
            .py_1()
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .shadow_lg()
            .child(
                div()
                    .pt_1()
                    .flex()
                    .flex_col()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("globe-row-", &bounds))
                    .children(rows),
            )
            .child(divider())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .on_children_prepainted(|bounds, _, _| {
                        for (name, bounds) in ["globe-new", "globe-manage", "globe-finder"].iter().zip(bounds) {
                            crate::probe::record(*name, bounds);
                        }
                    })
                    .child(
                        action("globe-new", PLUS, "New globe…")
                            .child(shortcut(Some(app_menu::NEW_GLOBE_KEYS)))
                            .child(div().flex_none().w(px(16.0)))
                            .on_click(cx.listener(|this, _, window, cx| this.open_new_globe(window, cx))),
                    )
                    .child(action("globe-manage", SETTINGS, "Manage globes…").on_click(cx.listener(|this, _, window, cx| {
                        this.globe_menu.open = false;
                        this.open_settings_section(crate::shell::pages::settings_page::SettingsSection::Globes, window, cx);
                    })))
                    .child(
                        action("globe-finder", FOLDER, "Show globes in Finder")
                            .on_click(cx.listener(|this, _, _, cx| this.show_globes_in_finder(cx))),
                    ),
            )
            .child(divider())
            .children(footer);
        div()
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if trigger.get().is_some_and(|bounds| bounds.contains(&event.position)) {
                    return;
                }
                this.globe_menu.open = false;
                cx.notify();
            }))
            .child(panel)
            .into_any_element()
    }
}

/// The rail's line between the globe and its companies.
pub(in crate::shell) fn rail_divider(theme: &Theme) -> Div {
    div().flex_none().w(px(28.0)).h(px(1.0)).my_1().bg(theme.border)
}
