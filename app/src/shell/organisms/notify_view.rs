//! The top bar's bell in every mode, its popover, and the toasts, as the Notifications boards
//! draw them. One inbox across all companies and modes; the badge counts only what needs you.
//! Code's panel bell stays as it is (Activity for that project).
//!
//! The popover: All / Needs you / Tasks / App with their counts, All companies, Mark all read,
//! the gear (Settings › Notifications), what needs you first and then the rest by day, with a
//! line between them rather than a caption over each. Up and Down pick a row, Return opens it,
//! Left and Right change the tab, Escape closes.
//!
//! Toasts sit bottom right, newest on top and Needs you pinned first, three at most; "+N more"
//! opens the bell.

use std::time::Instant;

use gpui::{
    AnyElement, Context, FontWeight, HighlightStyle, Hsla, KeyDownEvent, MouseDownEvent, SharedString, StyledText, Window,
    deferred, div, hsla, prelude::*, px, relative, rgb, svg,
};

use crate::notify::{self, Item, Level, Listing, Row, Tab};
use crate::shell::Shell;
use crate::shell::molecules::foxes::fox_badge;
use crate::shell::organisms::notify_center::Act;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::settings_page::SettingsSection;
use crate::tokens::brand;
use crate::tokens::icons::{BELL, BELL_FILLED, CHECK, CHEVRON_DOWN, CIRCLE_FADING_ARROW_UP, EYE, MOON, SETTINGS, X, icon};
use crate::tokens::theme::Theme;

/// The popover's footer: what is holding notifications back, if anything.
fn quiet_note(settings: &crate::ui_state::NotificationSettings) -> Option<String> {
    let clock = |minutes: u16| format!("{:02}:{:02}", minutes / 60, minutes % 60);
    if settings.do_not_disturb {
        Some("Do Not Disturb is on".to_string())
    } else if settings.quiet_hours {
        Some(format!("Quiet hours {}–{}", clock(settings.quiet_from), clock(settings.quiet_to)))
    } else {
        None
    }
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// The boards' greys.
const POP_BG: u32 = 0x161618;
const ROW_HOVER: u32 = 0x1b1b1e;
const LINE: u32 = 0x303032;
const MUTED: u32 = 0xAAA9AD;
const CAPTION: u32 = 0x8E8D91;
const REVIEW: u32 = 0x8AB4FF;
const FAILED: u32 = 0xF07A6A;
const INFO: u32 = 0x6B6A70;

/// A level's glyph: its colour, and what it shows.
fn glyph(level: Level, size: f32) -> AnyElement {
    let (fill, mark): (Hsla, AnyElement) = match level {
        Level::NeedsYou => (brand::fox_orange(), text_mark("?", size)),
        Level::Failed => (hex(FAILED), icon(X).size(px(size * 0.62)).text_color(brand::ink()).into_any_element()),
        Level::Paused => (hex(FAILED), text_mark("$", size * 0.8)),
        Level::Review => (hex(REVIEW), icon(EYE).size(px(size * 0.62)).text_color(brand::ink()).into_any_element()),
        Level::Done => (brand::cream(), icon(CHECK).size(px(size * 0.62)).text_color(brand::ink()).into_any_element()),
        Level::Info => (hex(INFO), div().text_size(px(size * 0.55)).font_weight(FontWeight::EXTRA_BOLD).text_color(brand::cream()).child("i").into_any_element()),
    };
    div().flex_none().size(px(size)).rounded_full().bg(fill).flex().items_center().justify_center().child(mark).into_any_element()
}

fn text_mark(mark: &'static str, size: f32) -> AnyElement {
    div().text_size(px(size * 0.69)).font_weight(FontWeight::EXTRA_BOLD).text_color(brand::ink()).child(mark).into_any_element()
}

/// Who: the bot's face with the level's glyph on its corner; the app's news a square tile.
fn face<A>(item: &Item<A>) -> AnyElement {
    if item.app {
        return div()
            .flex_none()
            .size(px(30.0))
            .rounded(px(6.0))
            .bg(hex(0x232326))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(CIRCLE_FADING_ARROW_UP).size(px(16.0)).text_color(brand::apricot()))
            .into_any_element();
    }
    let portrait = match item.who.is_empty() {
        true => div().size(px(30.0)).rounded_full().bg(hex(0x232326)).into_any_element(),
        false => fox_badge(&item.who, item.portrait.as_ref(), 30.0),
    };
    div()
        .flex_none()
        .relative()
        .size(px(30.0))
        .child(portrait)
        .child(div().absolute().right(px(-4.0)).bottom(px(-4.0)).rounded_full().border_2().border_color(hex(POP_BG)).child(glyph(item.level, 16.0)))
        .into_any_element()
}

/// "**Scout** wants to publish …": the name bold in cream, the rest after it.
fn line<A>(item: &Item<A>, theme: &Theme) -> AnyElement {
    let text = item.line();
    let bold = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(brand::cream()), ..Default::default() };
    let name = if item.who.is_empty() { 0 } else { item.who.len() };
    div()
        .text_size(px(13.5))
        .line_height(px(18.0))
        .text_color(theme.foreground)
        .child(StyledText::new(text).with_highlights(vec![(0..name, bold)]))
        .into_any_element()
}

/// Where: project and more, then the task's id in mono.
fn place<A>(item: &Item<A>, mono: &SharedString) -> AnyElement {
    let mut parts: Vec<AnyElement> = Vec::new();
    for (ix, part) in item.place.iter().enumerate() {
        if ix > 0 {
            parts.push(div().text_color(hex(0x4a4a4e)).child("·").into_any_element());
        }
        parts.push(div().child(part.clone()).into_any_element());
    }
    if let Some(id) = &item.task_id {
        if !parts.is_empty() {
            parts.push(div().text_color(hex(0x4a4a4e)).child("·").into_any_element());
        }
        parts.push(div().font_family(mono.clone()).text_size(px(11.5)).child(id.clone()).into_any_element());
    }
    div().mt(px(3.0)).flex().flex_wrap().items_center().gap(px(6.0)).text_size(px(12.0)).text_color(hex(MUTED)).children(parts).into_any_element()
}

/// A button as the boards draw them: the first one white, the rest outlined; "ghost" ones
/// (Later, Open Spend) bare.
fn button(id: SharedString, label: &str, primary: bool, cx: &mut Context<Shell>, on_click: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static) -> AnyElement {
    let ghost = matches!(label, "Later" | "Open Spend");
    let lead = match label {
        "Approve" | "Approve hire" => Some(CHECK),
        _ => None,
    };
    div()
        .id(id.clone())
        .h(px(28.0))
        .px(px(if ghost { 6.0 } else { 12.0 }))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(8.0))
        .border_1()
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .map(|this| {
            if primary {
                this.bg(hex(0xF6F5F4)).border_color(hex(0xF6F5F4)).text_color(brand::ink()).hover(|style| style.opacity(0.9))
            } else if ghost {
                this.border_color(gpui::transparent_black()).text_color(hex(MUTED)).hover(|style| style.text_color(hex(0xF6F5F4)))
            } else {
                this.bg(hex(ROW_HOVER)).border_color(hex(LINE)).text_color(hex(0xF6F5F4)).hover(|style| style.bg(hex(0x232326)))
            }
        })
        .when_some(lead, |this, lead| this.child(icon(lead).size(px(13.0)).text_color(if primary { brand::ink() } else { hex(0xF6F5F4) })))
        .child(label.to_string())
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            on_click(this, window, cx);
        }))
        .into_any_element()
}

fn actions(item: &Item<Act>, place: &'static str, ix: usize, cx: &mut Context<Shell>) -> Option<AnyElement> {
    if item.actions.is_empty() {
        return None;
    }
    let buttons: Vec<AnyElement> = item
        .actions
        .iter()
        .take(notify::MAX_ACTIONS)
        .enumerate()
        .map(|(n, (label, _))| {
            let key = item.key.clone();
            let id = SharedString::from(format!("{place}-act-{ix}-{n}"));
            probed(format!("{place}-act-{ix}-{n}"), button(id, label, n == 0 && item.level.alert(), cx, move |this, window, cx| {
                this.notice_act(&key, Some(n), window, cx)
            }))
        })
        .collect();
    Some(div().mt(px(9.0)).flex().gap(px(6.0)).children(buttons).into_any_element())
}

impl Shell {
    /// The bell in the top bar: filled with the count while something needs you, an outline
    /// when nothing does; orange while its popover is open.
    pub(in crate::shell) fn top_bell(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.notify.open;
        let count = self.notice_badge(cx);
        let color = if on { brand::ink() } else { hex(MUTED) };
        let bell = if count > 0 {
            svg().data(BELL_FILLED).flex_none().size(px(16.0)).text_color(color).into_any_element()
        } else {
            icon(BELL).size(px(16.0)).text_color(color).into_any_element()
        };
        let label = match count {
            0 => "Notifications".to_string(),
            1 => "Notifications, 1 needs you".to_string(),
            n => format!("Notifications, {n} need you"),
        };
        let button = div()
            .id("top-bell")
            .relative()
            .flex_none()
            .size(px(30.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .cursor_pointer()
            .when(on, |this| this.bg(brand::fox_orange()))
            .when(!on, |this| this.hover(|style| style.bg(hex(0x232326))))
            .child(bell)
            .when(count > 0, |this| {
                this.child(div().absolute().top(px(-3.0)).right(px(-5.0)).child(probed(
                    "top-bell-count",
                    div()
                        .min_w(px(16.0))
                        .h(px(16.0))
                        .px(px(4.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if on { brand::cream() } else { brand::fox_orange() })
                        .border_2()
                        .border_color(hex(0x101011))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(brand::ink())
                        .child(count.to_string()),
                )))
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_notices(window, cx)));
        let _ = theme;
        crate::ui::tooltip::Tooltip::new("top-bell-tip", label).trigger(probed("top-bell", button)).into_any_element()
    }

    pub(in crate::shell) fn toggle_notices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notify.open {
            self.close_notices(cx);
        } else {
            self.notify.open = true;
            self.notify.company_menu = false;
            self.notify.highlight = None;
            window.focus(&self.notify.focus, cx);
        }
        cx.notify();
    }

    /// Closes the popover: what it showed is read now.
    pub(in crate::shell) fn close_notices(&mut self, cx: &mut Context<Self>) {
        if !self.notify.open {
            return;
        }
        self.notify.open = false;
        self.notify.company_menu = false;
        let shown: Vec<String> = std::mem::take(&mut self.notify.shown).into_iter().collect();
        self.read_notices(&shown, cx);
        self.refocus = true;
        cx.notify();
    }

    fn mark_all_notices_read(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<String> = self
            .notice_items(cx)
            .into_iter()
            .filter(|item| self.notify.company.as_ref().is_none_or(|company| item.app || &item.company == company))
            .map(|item| item.key)
            .collect();
        self.read_notices(&keys, cx);
    }

    fn set_notice_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.notify.tab = tab;
        self.notify.highlight = None;
        cx.notify();
    }

    fn notice_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<String> = {
            let items = self.notice_items(cx);
            let listing = self.notice_listing(&items);
            listing.needs.iter().chain(&listing.today).chain(&listing.earlier).map(Row::key).collect()
        };
        let tab_ix = Tab::ALL.iter().position(|tab| *tab == self.notify.tab).unwrap_or(0);
        match event.keystroke.key.as_str() {
            "escape" => {
                if self.notify.company_menu {
                    self.notify.company_menu = false;
                    cx.notify();
                } else {
                    self.close_notices(cx);
                }
            },
            "down" if !rows.is_empty() => {
                self.notify.highlight = Some(self.notify.highlight.map_or(0, |ix| (ix + 1).min(rows.len() - 1)));
                cx.notify();
            },
            "up" if !rows.is_empty() => {
                self.notify.highlight = Some(self.notify.highlight.map_or(0, |ix| ix.saturating_sub(1)));
                cx.notify();
            },
            "enter" => {
                if let Some(key) = self.notify.highlight.and_then(|ix| rows.get(ix)).cloned() {
                    self.notice_act(&key, None, window, cx);
                }
            },
            "left" => self.set_notice_tab(Tab::ALL[(tab_ix + Tab::ALL.len() - 1) % Tab::ALL.len()], cx),
            "right" => self.set_notice_tab(Tab::ALL[(tab_ix + 1) % Tab::ALL.len()], cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn notice_listing<'a>(&self, items: &'a [Item<Act>]) -> Listing<'a, Act> {
        let today = loomfox_core::time::local(loomfox_core::time::now_secs()).date;
        notify::listing(items, self.notify.tab, self.notify.company.as_deref(), &today, |at| loomfox_core::time::local(at.max(0) as u64).date)
    }

    /// The bell's popover, over every mode.
    pub(in crate::shell) fn notice_popover(&mut self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.notify.open {
            return None;
        }
        let items = self.notice_items(cx);
        let today = loomfox_core::time::local(loomfox_core::time::now_secs()).date;
        let date = |at: i64| loomfox_core::time::local(at.max(0) as u64).date;
        let counts = notify::counts(&items, self.notify.company.as_deref(), &today, date);
        let listing = self.notice_listing(&items);
        let now = loomfox_core::time::now_secs() as i64;
        let mono = self.mono.clone();
        // Header: the title, Mark all read and the gear.
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pt(px(14.0))
            .pb(px(8.0))
            .pl(px(18.0))
            .pr(px(14.0))
            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child("Notifications"))
            .child(div().flex_1())
            .child(probed(
                "notify-read-all",
                div()
                    .id("notify-read-all")
                    .h(px(28.0))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hex(MUTED))
                    .hover(|style| style.text_color(hex(0xF6F5F4)))
                    .child(icon(CHECK).size(px(14.0)).text_color(hex(MUTED)))
                    .child("Mark all read")
                    .on_click(cx.listener(|this, _, _, cx| this.mark_all_notices_read(cx))),
            ))
            .child(probed(
                "notify-settings",
                crate::ui::tooltip::Tooltip::new("notify-settings-tip", "Notification settings").trigger(
                    div()
                        .id("notify-settings")
                        .size(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .text_color(hex(MUTED))
                        .hover(|style| style.text_color(hex(0xF6F5F4)))
                        .child(icon(SETTINGS).size(px(15.0)).text_color(hex(MUTED)))
                        .on_click(cx.listener(|this, _, window, cx| this.open_notice_settings(window, cx))),
                ),
            ));
        // Tabs with their counts, and the company filter.
        let tabs: Vec<AnyElement> = counts
            .iter()
            .map(|(tab, count)| {
                let tab = *tab;
                let on = tab == self.notify.tab;
                probed(
                    format!("notify-tab-{}", tab.probe()),
                    div()
                        .id(SharedString::from(format!("notify-tab-{}", tab.probe())))
                        .px(px(8.0))
                        .pt(px(10.0))
                        .pb(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .border_b_2()
                        .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if on { hex(0xF6F5F4) } else { hex(MUTED) })
                        .hover(|style| style.text_color(hex(0xF6F5F4)))
                        .child(tab.label())
                        .child(div().text_size(px(11.0)).text_color(if on { brand::fox_orange() } else { hex(CAPTION) }).child(count.to_string()))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_notice_tab(tab, cx))),
                )
            })
            .collect();
        let company_label = self
            .notify
            .company
            .as_ref()
            .and_then(|path| self.companies.iter().find(|company| &company.path == path))
            .map(|company| company.name.clone())
            .unwrap_or_else(|| "All companies".into());
        let filter = probed(
            "notify-company",
            div()
                .id("notify-company")
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .text_color(hex(CAPTION))
                .hover(|style| style.text_color(hex(0xF6F5F4)))
                .child(company_label)
                .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(hex(CAPTION)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.notify.company_menu = !this.notify.company_menu;
                    cx.notify();
                })),
        );
        let tab_row = div().flex().items_end().gap(px(2.0)).px(px(10.0)).border_b_1().border_color(hex(LINE)).children(tabs).child(div().flex_1()).child(
            div().pb(px(10.0)).pr(px(4.0)).child(filter),
        );
        // The list: what needs you, then today, then earlier, a line between them.
        let mut list: Vec<AnyElement> = Vec::new();
        let mut shown: Vec<String> = Vec::new();
        let mut ix = 0;
        for (n, rows) in [&listing.needs, &listing.today, &listing.earlier].into_iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            if !list.is_empty() {
                list.push(div().mx(px(12.0)).my(px(6.0)).h(px(1.0)).bg(hex(LINE)).into_any_element());
            }
            for row in rows {
                shown.extend(row.items().iter().map(|item| item.key.clone()));
                shown.push(row.key());
                list.push(self.notice_row(row, ix, n == 2, now, &mono, theme, cx));
                ix += 1;
            }
        }
        if listing.is_empty() {
            list.push(self.notice_empty(theme));
        }
        self.notify.shown.extend(shown);
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(hex(LINE))
            .text_size(px(12.0))
            .text_color(hex(CAPTION))
            .when_some(quiet_note(self.notification_settings()), |this, note| {
                this.child(icon(MOON).size(px(13.0)).text_color(hex(CAPTION))).child(note)
            })
            .child(div().flex_1())
            .child(probed(
                "notify-footer-settings",
                div()
                    .id("notify-footer-settings")
                    .cursor_pointer()
                    .text_color(hex(0xF6F5F4))
                    .hover(|style| style.text_color(brand::fox_orange()))
                    .child("Notification settings")
                    .on_click(cx.listener(|this, _, window, cx| this.open_notice_settings(window, cx))),
            ));
        let company_menu = self.notify.company_menu.then(|| self.notice_company_menu(cx));
        let panel = div()
            .id("notify-popover")
            .occlude()
            .track_focus(&self.notify.focus)
            .on_key_down(cx.listener(Self::notice_key))
            .relative()
            .w(px(440.0))
            .max_h(window.viewport_size().height.min(px(882.0)) - px(62.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(14.0))
            .border_1()
            .border_color(hex(LINE))
            .bg(hex(POP_BG))
            .shadow_lg()
            .child(header)
            .child(tab_row)
            .child(
                div()
                    .id("notify-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.0))
                    .py(px(2.0))
                    .child(div().flex().flex_col().children(list)),
            )
            .child(footer)
            .children(company_menu);
        // The dim below the top bar closes it; the bell toggles it.
        let overlay = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(
                div()
                    .id("notify-dim")
                    .occlude()
                    .absolute()
                    .top(px(48.0))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .bg(hsla(240.0 / 360.0, 0.04, 0.045, 0.55))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_notices(cx))),
            )
            .child(div().absolute().top(px(50.0)).right(px(86.0)).child(probed("notify-popover", panel)));
        Some(deferred(overlay).with_priority(5).into_any_element())
    }

    fn notice_company_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut options: Vec<(String, Option<std::path::PathBuf>)> = vec![("All companies".into(), None)];
        options.extend(self.companies.iter().map(|company| (company.name.clone(), Some(company.path.clone()))));
        let rows: Vec<AnyElement> = options
            .into_iter()
            .enumerate()
            .map(|(ix, (name, path))| {
                let on = self.notify.company == path;
                probed(
                    format!("notify-company-{ix}"),
                    div()
                        .id(("notify-company-row", ix))
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .hover(|style| style.bg(hex(0x232326)))
                        .child(div().flex_1().child(name))
                        .when(on, |this| this.child(icon(CHECK).size(px(13.0)).text_color(brand::fox_orange())))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.notify.company = path.clone();
                            this.notify.company_menu = false;
                            this.notify.highlight = None;
                            cx.notify();
                        })),
                )
            })
            .collect();
        div()
            .id("notify-company-menu")
            .occlude()
            .absolute()
            .top(px(88.0))
            .right(px(12.0))
            .w(px(220.0))
            .p(px(4.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(hex(LINE))
            .bg(hex(ROW_HOVER))
            .shadow_lg()
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element()
    }

    fn open_notice_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_notices(cx);
        self.open_settings_section(SettingsSection::Notifications, window, cx);
    }

    /// Nothing to list: on Needs you, what the bots are doing meanwhile.
    fn notice_empty(&self, theme: &Theme) -> AnyElement {
        let text = match self.notify.tab {
            Tab::NeedsYou => {
                let doing: usize = self
                    .companies
                    .iter()
                    .filter(|company| self.notify.company.as_ref().is_none_or(|path| &company.path == path))
                    .map(|company| company.home.doing)
                    .sum();
                match doing {
                    0 => "Nothing needs you.".to_string(),
                    1 => "Nothing needs you. Bots are working on 1 task.".to_string(),
                    n => format!("Nothing needs you. Bots are working on {n} tasks."),
                }
            },
            Tab::App => "No news from Loomfox.".to_string(),
            Tab::All | Tab::Tasks => "You're all caught up.".to_string(),
        };
        probed(
            "notify-empty",
            div().w_full().px(px(20.0)).py(px(40.0)).flex().justify_center().text_size(px(13.0)).text_color(theme.muted_foreground).child(text),
        )
    }

    /// One row: who and glyph, the line, where, a question quoted, up to two buttons, the time
    /// and the unread dot. A task's several updates are one row with each update listed.
    #[allow(clippy::too_many_arguments)]
    fn notice_row(&self, row: &Row<Act>, ix: usize, earlier: bool, now: i64, mono: &SharedString, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let item = row.newest();
        let members = row.items();
        let unread = members.iter().any(|member| !self.notify.store.is_read(&member.key));
        let lit = self.notify.highlight == Some(ix);
        let key = row.key();
        let time = if earlier && now - item.at < 2 * 86_400 && now - item.at >= 3600 {
            "Yesterday".to_string()
        } else {
            crate::activity::ago(item.at, now)
        };
        let mut body = div().flex_1().min_w_0().flex().flex_col();
        match row {
            Row::One(_) => {
                body = body.child(line(item, theme)).child(place(item, mono));
                if let Some(quote) = &item.quote {
                    body = body.child(
                        div()
                            .mt(px(7.0))
                            .px(px(9.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(hex(0x2a2a2d))
                            .bg(hex(0x101011))
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .text_color(hex(0xF6F5F4))
                            .child(quote.clone()),
                    );
                }
                // Only what you act on keeps its buttons in the bell.
                if item.level.alert() {
                    body = body.children(actions(item, "notify", ix, cx));
                }
            },
            Row::Group(items) => {
                let title = item.group_title.clone().unwrap_or_default();
                let same = items.iter().all(|other| other.who == item.who);
                let summary = Item {
                    text: if same { format!("· {} updates on “{title}”", items.len()) } else { format!("{} updates on “{title}”", items.len()) },
                    who: if same { item.who.clone() } else { String::new() },
                    ..(*item).clone()
                };
                let steps: Vec<AnyElement> = items
                    .iter()
                    .map(|other| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(glyph(other.level, 12.0))
                            .child(if other.step.is_empty() { other.line() } else { other.step.clone() })
                            .into_any_element()
                    })
                    .collect();
                body = body.child(line(&summary, theme)).child(place(item, mono)).child(
                    div().mt(px(8.0)).ml(px(2.0)).pl(px(10.0)).border_l_1().border_color(hex(LINE)).flex().flex_col().gap(px(4.0)).text_size(px(12.0)).text_color(hex(MUTED)).children(steps),
                );
            },
        }
        let row_el = div()
            .id(("notify-row", ix))
            .relative()
            .w_full()
            .flex()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(11.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .when(lit, |this| this.bg(hex(ROW_HOVER)))
            .hover(|style| style.bg(hex(ROW_HOVER)))
            .when(unread, |this| this.child(div().absolute().left(px(3.0)).top(px(20.0)).size(px(5.0)).rounded_full().bg(brand::fox_orange())))
            .child(face(item))
            .child(body)
            .child(div().flex_none().text_size(px(12.0)).text_color(hex(CAPTION)).child(time))
            .on_click(cx.listener(move |this, _, window, cx| this.notice_act(&key, None, window, cx)));
        probed(format!("notify-row-{ix}"), row_el.into_any_element())
    }

    /// The toasts, bottom right; "+N more" opens the bell.
    pub(in crate::shell) fn notice_toasts(&self, theme: &Theme, code_footer: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.notify.toasts.list.is_empty() || self.notify.open {
            return None;
        }
        let items = self.notice_items(cx);
        let (shown, more) = self.notify.toasts.visible();
        let now = Instant::now();
        let mono = self.mono.clone();
        let mut cards: Vec<AnyElement> = Vec::new();
        for (ix, toast) in shown.iter().enumerate() {
            let Some(item) = items.iter().find(|item| item.key == toast.key) else { continue };
            let key = item.key.clone();
            let hover_key = item.key.clone();
            let close_key = item.key.clone();
            let edge = match item.level {
                Level::NeedsYou => Some(brand::fox_orange().opacity(0.55)),
                Level::Failed | Level::Paused => Some(hex(FAILED).opacity(0.55)),
                _ => None,
            };
            let spent = toast.spent(now);
            let card = div()
                .id(("notify-toast", ix))
                .occlude()
                .relative()
                .w(px(380.0))
                .flex()
                .gap(px(10.0))
                .p(px(12.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(edge.unwrap_or(hex(0x3A3A3D)))
                .bg(hex(ROW_HOVER))
                .shadow_lg()
                .overflow_hidden()
                .cursor_pointer()
                .child(face(item))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(line(item, theme))
                        .child(place(item, &mono))
                        .children(actions(item, "toast", ix, cx)),
                )
                .child(probed(
                    format!("toast-close-{ix}"),
                    div()
                        .id(("toast-close", ix))
                        .flex_none()
                        .size(px(20.0))
                        .flex()
                        .justify_center()
                        .text_color(hex(CAPTION))
                        .hover(|style| style.text_color(hex(0xF6F5F4)))
                        .child(icon(X).size(px(14.0)).text_color(hex(CAPTION)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.dismiss_toast(&close_key, cx);
                        })),
                ))
                .when(toast.total.is_some() && item.level == Level::Review, |this| {
                    this.child(div().absolute().left_0().bottom_0().h(px(2.0)).w(relative(1.0 - spent)).bg(hex(REVIEW)))
                })
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.notify.toasts.hover(&hover_key, *hovered, Instant::now());
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.notice_act(&key, None, window, cx)));
            cards.push(probed(format!("toast-{ix}"), card));
        }
        if more > 0 {
            cards.push(probed(
                "toast-more",
                div()
                    .id("toast-more")
                    .occlude()
                    .self_end()
                    .h(px(28.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .border_1()
                    .border_color(hex(0x3A3A3D))
                    .bg(hex(ROW_HOVER))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(|style| style.bg(hex(0x232326)))
                    .child(format!("+{more} more"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_notices(window, cx))),
            ));
        }
        let stack = div()
            .absolute()
            .right(px(20.0))
            .bottom(px(if code_footer { 44.0 } else { 20.0 }))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(10.0))
            .children(cards);
        Some(deferred(stack).with_priority(3).into_any_element())
    }

    /// ×: a toast goes. What needs you stays in the bell; anything else counts as seen.
    fn dismiss_toast(&mut self, key: &str, cx: &mut Context<Self>) {
        let level = self.notify.toasts.list.iter().find(|toast| toast.key == key).map(|toast| toast.level);
        self.notify.toasts.remove(key);
        if level.is_some_and(|level| level != Level::NeedsYou) {
            self.read_notices(&[key.to_string()], cx);
        }
        cx.notify();
    }
}

/// The Notify me menu's last entry, Tell me when it's done.
const TELL: usize = 4;

impl Shell {
    fn choose_task_notify(&mut self, task: &str, choose: Option<notify::TaskMode>, cx: &mut Context<Self>) {
        let task = task.to_string();
        self.change_notifications(cx, |settings| match choose {
            Some(mode) => {
                settings.tasks.insert(task, mode);
            },
            None => {
                settings.tasks.remove(&task);
            },
        });
    }

    fn toggle_tell_done(&mut self, task: &str, cx: &mut Context<Self>) {
        let task = task.to_string();
        self.change_notifications(cx, |settings| {
            if !settings.tell_done.remove(&task) {
                settings.tell_done.insert(task);
            }
        });
    }

    /// Up and Down pick an entry, Return chooses it, Escape closes the menu.
    fn task_notify_key(&mut self, event: &KeyDownEvent, task: &str, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => {
                self.notify.task_menu = false;
                self.notify.task_highlight = None;
            },
            "down" => self.notify.task_highlight = Some(self.notify.task_highlight.map_or(0, |ix| (ix + 1).min(TELL))),
            "up" => self.notify.task_highlight = Some(self.notify.task_highlight.map_or(0, |ix| ix.saturating_sub(1))),
            "enter" => match self.notify.task_highlight {
                Some(TELL) => self.toggle_tell_done(task, cx),
                Some(0) => self.choose_task_notify(task, None, cx),
                Some(ix) => self.choose_task_notify(task, notify::TaskMode::ALL.get(ix - 1).copied(), cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The task page's "Notify me": how much this task tells you, always showing the current
    /// choice so it is never a hidden mute. A task never set follows Settings.
    pub(in crate::shell) fn task_notify_button(&self, company: &std::path::Path, project: &str, key: &str, id: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let task = notify::task_key(company, project, key);
        let settings = self.notification_settings();
        let mode = settings.tasks.get(&task).copied();
        let tell_done = settings.tell_done.contains(&task);
        let open = self.notify.task_menu;
        let lit = self.notify.task_highlight;
        let label = match mode {
            Some(mode) => format!("Notify me: {}", mode.label()),
            None => "Notify me: Default".to_string(),
        };
        let muted = mode == Some(notify::TaskMode::Mute);
        let keys_task = task.clone();
        // The keys live on the always-drawn button, so the menu answers them from its first frame.
        let trigger = div()
            .id("tp-notify")
            .track_focus(&self.notify.task_focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if this.notify.task_menu {
                    this.task_notify_key(event, &keys_task, cx);
                } else if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.notify.task_menu = true;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .h(px(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(if open { brand::fox_orange() } else { theme.border })
            .cursor_pointer()
            .text_xs()
            .text_color(theme.foreground)
            .hover(|style| style.border_color(theme.ring))
            .child(icon(if muted { BELL } else { BELL_FILLED }).size(px(13.0)).text_color(if muted { theme.muted_foreground } else { brand::fox_orange() }))
            .child(label)
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let option = |ix: usize, title: &'static str, line: &'static str, on: bool, choose: Option<notify::TaskMode>, cx: &mut Context<Self>| {
            let task = task.clone();
            probed(
                format!("tp-notify-{ix}"),
                div()
                    .id(("tp-notify-option", ix))
                    .w_full()
                    .flex()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .when(on, |this| this.bg(hex(0x26262a)))
                    .when(lit == Some(ix), |this| this.bg(hex(0x2c2c30)))
                    .hover(|style| style.bg(hex(0x232326)))
                    .child(div().flex_none().w(px(14.0)).pt(px(2.0)).when(on, |this| this.child(icon(CHECK).size(px(13.0)).text_color(brand::fox_orange()))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(title))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(line)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_task_notify(&task, choose, cx))),
            )
        };
        let mut rows = vec![option(0, "Default", "As Settings › Notifications says", mode.is_none(), None, cx)];
        for (ix, choice) in notify::TaskMode::ALL.into_iter().enumerate() {
            rows.push(option(ix + 1, choice.label(), choice.line(), mode == Some(choice), Some(choice), cx));
        }
        let tell = {
            let task = task.clone();
            probed(
                "tp-notify-done",
                div()
                    .id("tp-notify-done")
                    .w_full()
                    .flex()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .when(muted, |this| this.opacity(0.5))
                    .when(lit == Some(TELL), |this| this.bg(hex(0x2c2c30)))
                    .hover(|style| style.bg(hex(0x232326)))
                    .child(div().flex_none().w(px(14.0)).pt(px(2.0)).when(tell_done, |this| this.child(icon(CHECK).size(px(13.0)).text_color(brand::fox_orange()))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child("Tell me when it’s done"))
                            .child(div().text_xs().text_color(theme.muted_foreground).child("Turns off after this task finishes.")),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_tell_done(&task, cx))),
            )
        };
        let body = div()
            .w(px(300.0))
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().px(px(10.0)).pt(px(4.0)).pb(px(6.0)).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(format!("Notify me about {id}")))
            .children(rows)
            .child(div().my(px(4.0)).mx(px(4.0)).h(px(1.0)).bg(theme.border))
            .child(tell);
        crate::ui::popover::Popover::new("tp-notify-menu", open)
            .side(crate::ui::popover::Side::Bottom)
            .align(crate::ui::popover::Align::End)
            .width(px(300.0))
            .padded(false)
            .initial_focus(self.notify.task_focus.clone())
            .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                this.notify.task_menu = *open;
                this.notify.task_highlight = None;
                if *open {
                    window.focus(&this.notify.task_focus, cx);
                }
                cx.notify();
            }))
            .trigger(probed("tp-notify", trigger))
            .when(open, |this| this.child(body))
            .into_any_element()
    }
}
