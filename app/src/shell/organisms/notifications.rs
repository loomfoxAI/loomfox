//! Settings › Notifications and what it governs, as the Settings board draws it: where each
//! type goes besides the bell (a toast, a macOS banner) and its sound, quiet hours with Needs
//! you breaking through, an override per company, and macOS's permission. Below them, Orca's
//! switches that still apply (notifications on, the Dock's count, focus, the terminal bell).
//! Posting and sounds go through [`crate::platform`], which does nothing off macOS.

use std::path::{Path, PathBuf};
use std::time::Instant;

use gpui::{AnyElement, App, Context, EntityId, FontWeight, Hsla, SharedString, div, prelude::*, px};

use crate::activity::{Notice, SOUND_CHOICES, coalesce_sound, notice_sound, should_notify, sound_for};
use crate::notify::{CompanyMode, Level, Permission};
use crate::shell::Shell;
use crate::shell::organisms::storage::switch_row;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, CHEVRON_DOWN, EYE, PLAY, VOLUME_OFF, X, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::{Align, Side};
use crate::ui::switch::Switch;
use crate::ui_state::{NotificationSettings, NoticeSound};

/// Settings › Notifications' menus that are open (a sound picker, a quiet-hours end, a
/// company's override), and the last notice sound played (for [`coalesce_sound`]).
#[derive(Default)]
pub(in crate::shell) struct NoticeSounds {
    pub menu: Option<Level>,
    /// Quiet hours' From (false) or To (true) picker.
    pub quiet_menu: Option<bool>,
    /// A company's override menu, by its folder.
    pub company_menu: Option<PathBuf>,
    last: Option<(Instant, Notice)>,
}

/// The matrix's rows, in the board's order.
const ROWS: [Level; 6] = [Level::NeedsYou, Level::Failed, Level::Paused, Level::Review, Level::Done, Level::Info];

fn row_id(level: Level) -> &'static str {
    match level {
        Level::NeedsYou => "needs",
        Level::Failed => "failures",
        Level::Paused => "budgets",
        Level::Review => "review",
        Level::Done => "done",
        Level::Info => "app",
    }
}

fn row_title(level: Level) -> &'static str {
    match level {
        Level::NeedsYou => "Needs you",
        Level::Failed => "Failures",
        Level::Paused => "Budgets",
        Level::Review => "Ready for review",
        Level::Done => "Done",
        Level::Info => "App and account",
    }
}

fn row_line(level: Level) -> &'static str {
    match level {
        Level::NeedsYou => "Approvals, questions, sign-ins",
        Level::Failed => "Failed tasks, interrupted runs, connectors",
        Level::Paused => "At 80% and when a bot pauses",
        Level::Review => "Tasks in review, PRs",
        Level::Done => "Finished tasks and workflow runs",
        Level::Info => "Updates, members, billing",
    }
}

/// `minutes` after midnight as `22:00`.
fn clock(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// The matrix's column widths: the bell, Toast, macOS, then Sound.
const COLUMN: f32 = 76.0;
const SOUND_COLUMN: f32 = 150.0;

/// The files "Add your own…" takes.
const SOUND_FILES: [&str; 5] = ["aiff", "wav", "mp3", "caf", "m4a"];

fn is_sound_file(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| SOUND_FILES.contains(&ext.to_ascii_lowercase().as_str()))
}

impl Shell {
    pub(in crate::shell) fn notification_settings(&self) -> &NotificationSettings {
        &self.projects.state.notifications
    }

    pub(in crate::shell) fn change_notifications(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut NotificationSettings)) {
        change(&mut self.projects.state.notifications);
        self.projects.state.save();
        cx.notify();
    }

    pub(in crate::shell) fn is_muted(&self, path: &Path) -> bool {
        self.projects.state.muted.contains(&path.to_string_lossy().to_string())
    }

    /// Whether tab `id` is the one on screen: Code showing, the window in front, and the tab
    /// active in the selected worktree. Orca asks this of the worktree; Loomfox of the tab.
    pub(in crate::shell) fn looked_at(&self, id: EntityId, cx: &App) -> bool {
        let shown = self.mode == crate::shell::CODE_MODE && !self.agent_settings.open && cx.active_window().is_some();
        shown && self.active_tab().and_then(|tab| tab.terminal()).is_some_and(|view| view.entity_id() == id)
    }

    /// Posts `notice` for the tab `id` in worktree `path`, unless settings, a mute or focus
    /// say not to. True when it should sound: give those to [`Self::play_notice_sounds`].
    pub(in crate::shell) fn post_notice(&self, notice: Notice, tag: &str, body: &str, path: &Path, id: EntityId, cx: &App) -> bool {
        let (muted, looked_at) = (self.is_muted(path), self.looked_at(id, cx));
        if should_notify(self.notification_settings(), notice, muted, looked_at) {
            crate::platform::notify(tag, notice.title(), body, notice == Notice::NeedsInput);
        }
        sound_for(self.notification_settings(), notice, muted, looked_at).is_some()
    }

    /// One sound for the notices posted together: the most urgent, and nothing while a sound as
    /// urgent played a moment ago.
    pub(in crate::shell) fn play_notice_sounds(&mut self, batch: &[Notice]) {
        let now = Instant::now();
        let Some(notice) = coalesce_sound(self.notice_sounds.last, batch, now) else { return };
        if let Some(sound) = notice_sound(self.notification_settings(), notice) {
            crate::platform::play_notice_sound(sound);
            self.notice_sounds.last = Some((now, notice));
        }
    }

    /// The top bar's sound for a new notification of `level`, its type's own; nothing while a
    /// sound at least as urgent played a moment ago.
    pub(in crate::shell) fn play_level_sound(&mut self, level: crate::notify::Level) {
        use crate::notify::Level;
        let notice = match level {
            Level::NeedsYou => Notice::NeedsInput,
            Level::Failed | Level::Paused => Notice::Failed,
            Level::Review | Level::Done | Level::Info => Notice::Complete,
        };
        let now = Instant::now();
        if coalesce_sound(self.notice_sounds.last, &[notice], now).is_none() {
            return;
        }
        let sound = self.notification_settings().sound_of(level).clone();
        if sound != NoticeSound::None {
            crate::platform::play_notice_sound(&sound);
            self.notice_sounds.last = Some((now, notice));
        }
    }

    /// A sound picker's choice: saved, and played as a preview.
    fn set_notice_sound(&mut self, kind: Level, sound: NoticeSound, cx: &mut Context<Self>) {
        self.notice_sounds.menu = None;
        crate::platform::play_notice_sound(&sound);
        self.change_notifications(cx, |settings| *settings.sound_of_mut(kind) = sound);
    }

    /// "Add your own…": a sound file for `kind`. Checks pick `LOOMFOX_SCREENSHOT_PICK_SOUND`.
    fn choose_notice_sound(&mut self, kind: Level, cx: &mut Context<Self>) {
        self.notice_sounds.menu = None;
        #[cfg(feature = "screenshot")]
        if let Some(path) = std::env::var_os("LOOMFOX_SCREENSHOT_PICK_SOUND") {
            let path = PathBuf::from(path);
            if is_sound_file(&path) {
                self.set_notice_sound(kind, NoticeSound::File(path), cx);
            }
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as sound".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next().filter(|path: &PathBuf| is_sound_file(path)) else { return };
            let _ = this.update(cx, |this, cx| this.set_notice_sound(kind, NoticeSound::File(path), cx));
        })
        .detach();
    }


    /// A type's sound picker: play, the name, and the menu of sounds.
    fn sound_picker(&self, kind: Level, settings: &NotificationSettings, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = row_id(kind);
        let sound = settings.sound_of(kind).clone();
        let open = self.notice_sounds.menu == Some(kind);
        let play = match sound {
            NoticeSound::None => div()
                .flex_none()
                .size(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(VOLUME_OFF).size(px(12.0)).text_color(theme.muted_foreground))
                .into_any_element(),
            _ => probed(
                format!("notify-sound-play-{id}"),
                div()
                    .id(SharedString::from(format!("notify-sound-play-{id}")))
                    .flex_none()
                    .size(px(20.0))
                    .rounded_full()
                    .bg(theme.secondary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(icon(PLAY).size(px(10.0)).text_color(theme.foreground))
                    .on_click({
                        let sound = sound.clone();
                        move |_, _, _| crate::platform::play_notice_sound(&sound)
                    }),
            ),
        };
        let none = sound == NoticeSound::None;
        let chip = div()
            .id(SharedString::from(format!("notify-sound-{id}")))
            // The pill less its padding, border and play button: the chevron sits at its end.
            .w(px(106.0))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(if none { theme.muted_foreground } else { theme.foreground })
                    .child(sound.label()),
            )
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut menu = DropdownMenu::new(SharedString::from(format!("notify-sound-menu-{id}")), open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(180.0))
            .trigger(probed(format!("notify-sound-{id}"), chip))
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.notice_sounds.menu = open.then_some(kind);
                cx.notify();
            }));
        // The list, plus the current choice when it isn't in it (Failures' Bonk, or a file).
        let mut choices: Vec<NoticeSound> = std::iter::once(NoticeSound::None).chain(SOUND_CHOICES.iter().map(|name| NoticeSound::named(name))).collect();
        if !choices.contains(&sound) {
            choices.push(sound.clone());
        }
        for choice in choices {
            let selected = choice == sound;
            menu = menu.item(
                MenuItem::new(choice.label())
                    .radio(selected)
                    .close_on_select(true)
                    .on_select(cx.listener(move |this, _, _, cx| this.set_notice_sound(kind, choice.clone(), cx))),
            );
        }
        let menu = menu
            .separator()
            .item(MenuItem::new("Add your own…").muted(true).on_select(cx.listener(move |this, _, _, cx| this.choose_notice_sound(kind, cx))));
        div()
            .flex_none()
            .w(px(SOUND_COLUMN))
            .h(px(30.0))
            .pl(px(5.0))
            .pr_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(if open { brand::fox_orange() } else { theme.border })
            .bg(theme.background)
            .when(!settings.sound, |this| this.opacity(0.5))
            .child(play)
            .child(menu)
            .into_any_element()
    }

    /// One row of the matrix: the type, the bell (always on), Toast, macOS, and its sound.
    fn matrix_row(&self, kind: Level, settings: &NotificationSettings, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = row_id(kind);
        let (fill, mark): (Hsla, AnyElement) = match kind {
            Level::NeedsYou => (brand::fox_orange(), div().text_xs().font_weight(FontWeight::BOLD).child("?").into_any_element()),
            Level::Failed => (brand::failed(), icon(X).size(px(12.0)).text_color(brand::ink()).into_any_element()),
            Level::Paused => (brand::failed(), div().text_size(px(10.0)).font_weight(FontWeight::BOLD).child("$").into_any_element()),
            Level::Review => (gpui::rgb(0x8AB4FF).into(), icon(EYE).size(px(12.0)).text_color(brand::ink()).into_any_element()),
            Level::Done => (brand::done(), icon(CHECK).size(px(12.0)).text_color(brand::ink()).into_any_element()),
            Level::Info => (gpui::rgb(0x6B6A70).into(), div().text_size(px(10.0)).font_weight(FontWeight::BOLD).text_color(brand::cream()).child("i").into_any_element()),
        };
        let glyph = div().flex_none().size(px(18.0)).rounded_full().bg(fill).text_color(brand::ink()).flex().items_center().justify_center().child(mark);
        let channels = settings.channels(kind);
        let cell = |element: AnyElement| div().flex_none().w(px(COLUMN)).flex().justify_center().child(element).into_any_element();
        // Everything always lands in the bell: its switch only says so.
        let bell = Switch::new(SharedString::from(format!("notify-bell-{id}")), true).disabled(true);
        let toast = probed(
            format!("notify-toast-{id}"),
            Switch::new(SharedString::from(format!("notify-toast-{id}")), channels.toast).on_toggle(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.change_notifications(cx, |settings| *settings.channels_mut(kind).0 = on);
            })),
        );
        let macos = probed(
            format!("notify-macos-{id}"),
            Switch::new(SharedString::from(format!("notify-macos-{id}")), channels.macos)
                .disabled(!settings.enabled)
                .on_toggle(cx.listener(move |this, on: &bool, _, cx| {
                    let on = *on;
                    this.change_notifications(cx, |settings| *settings.channels_mut(kind).1 = on);
                })),
        );
        div()
            .flex()
            .items_center()
            .gap_2()
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(glyph)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(row_title(kind)))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(row_line(kind))),
                    ),
            )
            .child(cell(div().opacity(0.45).child(bell).into_any_element()))
            .child(cell(toast))
            .child(cell(macos))
            .child(self.sound_picker(kind, settings, theme, cx))
            .into_any_element()
    }

    /// Quiet hours' From or To: a menu of the hours.
    fn quiet_picker(&self, to: bool, settings: &NotificationSettings, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let value = if to { settings.quiet_to } else { settings.quiet_from };
        let id = if to { "notify-quiet-to" } else { "notify-quiet-from" };
        let open = self.notice_sounds.quiet_menu == Some(to);
        let chip = div()
            .id(id)
            .px(px(6.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(if open { brand::fox_orange() } else { theme.border })
            .cursor_pointer()
            .text_color(theme.foreground)
            .child(clock(value));
        let mut menu = DropdownMenu::new(SharedString::from(format!("{id}-menu")), open)
            .side(Side::Bottom)
            .width(px(110.0))
            .trigger(probed(id, chip))
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.notice_sounds.quiet_menu = open.then_some(to);
                cx.notify();
            }));
        for hour in 0..24u16 {
            let minutes = hour * 60;
            menu = menu.item(MenuItem::new(clock(minutes)).radio(minutes == value).close_on_select(true).on_select(cx.listener(move |this, _, _, cx| {
                this.notice_sounds.quiet_menu = None;
                this.change_notifications(cx, |settings| if to { settings.quiet_to = minutes } else { settings.quiet_from = minutes });
            })));
        }
        menu.into_any_element()
    }

    /// A company's row: its initials, name and override.
    fn notify_company_row(&self, path: PathBuf, name: &str, mode: CompanyMode, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.notice_sounds.company_menu.as_ref() == Some(&path);
        let initials: String = name.split_whitespace().filter_map(|word| word.chars().next()).take(2).collect::<String>().to_uppercase();
        let chip = div()
            .id(("notify-company-mode", ix))
            .h(px(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(if open { brand::fox_orange() } else { theme.border })
            .cursor_pointer()
            .text_sm()
            .child(mode.label())
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let menu_path = path.clone();
        let mut menu = DropdownMenu::new(("notify-company-mode-menu", ix), open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(170.0))
            .trigger(probed(format!("notify-company-mode-{ix}"), chip))
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.notice_sounds.company_menu = open.then(|| menu_path.clone());
                cx.notify();
            }));
        for choice in CompanyMode::ALL {
            let path = path.clone();
            menu = menu.item(MenuItem::new(choice.label()).radio(choice == mode).close_on_select(true).on_select(cx.listener(move |this, _, _, cx| {
                this.notice_sounds.company_menu = None;
                let key = path.display().to_string();
                this.change_notifications(cx, |settings| {
                    if choice == CompanyMode::Default {
                        settings.companies.remove(&key);
                    } else {
                        settings.companies.insert(key, choice);
                    }
                });
            })));
        }
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_none()
                    .size(px(24.0))
                    .rounded(px(6.0))
                    .bg(theme.secondary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(initials),
            )
            .child(div().flex_1().min_w_0().truncate().text_size(px(13.5)).child(name.to_string()))
            .child(menu)
            .into_any_element()
    }

    /// Settings › Notifications.
    pub(in crate::shell) fn notifications_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.notification_settings().clone();
        let on = settings.enabled;
        let card = |rows: Vec<AnyElement>| {
            div().flex().flex_col().gap_3().px_5().py_4().rounded_lg().border_1().border_color(theme.border).bg(brand::panel_raised()).children(rows)
        };
        let switch = |id: &'static str, value: bool, title: &str, line: &str, set: fn(&mut NotificationSettings, bool), cx: &mut Context<Self>| {
            switch_row(
                id,
                value,
                title,
                line,
                None,
                theme,
                cx.listener(move |this, value: &bool, _, cx| {
                    let value = *value;
                    this.change_notifications(cx, |settings| set(settings, value));
                }),
            )
        };
        // The matrix.
        let column = |text: &'static str| div().flex_none().w(px(COLUMN)).flex().justify_center().child(text);
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .pb(px(8.0))
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().child("Type"))
            .child(column("In the bell"))
            .child(column("Toast"))
            .child(column("macOS"))
            .child(div().flex_none().w(px(SOUND_COLUMN)).child("Sound"))
            .into_any_element();
        let matrix = div()
            .flex()
            .flex_col()
            .px_5()
            .pt_4()
            .pb_1()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(header)
            .children(ROWS.into_iter().map(|kind| self.matrix_row(kind, &settings, theme, cx)).collect::<Vec<_>>());
        // Quiet hours, break-through, sound, Do Not Disturb: two by two.
        let quiet_line = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(self.quiet_picker(false, &settings, theme, cx))
            .child("–")
            .child(self.quiet_picker(true, &settings, theme, cx))
            .child("· every day");
        let quiet = div()
            .flex()
            .gap_3()
            .items_start()
            .child(div().pt(px(2.0)).child(probed(
                "notify-quiet",
                Switch::new("notify-quiet", settings.quiet_hours).on_toggle(cx.listener(|this, value: &bool, _, cx| {
                    let value = *value;
                    this.change_notifications(cx, |settings| settings.quiet_hours = value);
                })),
            )))
            .child(div().flex_1().min_w_0().flex().flex_col().gap_1().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Quiet hours")).child(quiet_line))
            .into_any_element();
        let pair = |left: AnyElement, right: AnyElement| div().flex().gap(px(28.0)).child(div().flex_1().min_w_0().child(left)).child(div().flex_1().min_w_0().child(right)).into_any_element();
        let quiet_card = card(vec![
            pair(
                quiet,
                switch(
                    "notify-break-through",
                    settings.break_through,
                    "Needs you can break through",
                    "Quiet hours and macOS Focus",
                    |settings, value| settings.break_through = value,
                    cx,
                ),
            ),
            pair(
                switch("notify-sound", settings.sound, "Sound", "Pick a sound per type above · follows macOS volume", |settings, value| settings.sound = value, cx),
                switch(
                    "notify-dnd",
                    settings.do_not_disturb,
                    "Do Not Disturb",
                    "Everything waits in the bell until you turn this off. The Loomfox icon in the menu bar has it too.",
                    |settings, value| settings.do_not_disturb = value,
                    cx,
                ),
            ),
        ]);
        // Per company.
        let companies: Vec<AnyElement> = self
            .companies
            .iter()
            .enumerate()
            .map(|(ix, company)| {
                let mode = settings.companies.get(&company.path.display().to_string()).copied().unwrap_or_default();
                self.notify_company_row(company.path.clone(), &company.name, mode, ix, theme, cx)
            })
            .collect();
        let per_company = div()
            .flex()
            .flex_col()
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Per company"))
            .child(div().mt_1().mb(px(6.0)).text_xs().text_color(theme.muted_foreground).child("Override for a whole company. Tasks can still be set one by one with Notify me."))
            .children(companies);
        // macOS's permission.
        let permission = crate::platform::banner_permission();
        let asking = crate::platform::asking_banner_permission();
        // Not asked yet: the reason first, then Turn on asks macOS (never at launch).
        let turn_on = permission == Permission::NotAsked && !asking;
        let (bold, rest, open) = match permission {
            _ if asking => ("Waiting for macOS…", "Answer macOS's prompt to turn banners on.", false),
            Permission::Allowed => ("macOS permission is on.", "Banners use the alert style for Needs you and Failures.", true),
            Permission::Denied => ("macOS permission is off.", "Loomfox can't show banners until you turn it on.", true),
            Permission::NotAsked => ("Banners are off for now.", "With them on, a bot that needs you reaches you even when Loomfox is in the background. macOS asks once.", false),
            Permission::Unavailable => ("macOS banners need the installed app.", "Toasts and the bell still work here.", false),
        };
        let permission_card = div()
            .flex()
            .gap(px(10.0))
            .items_start()
            .px(px(16.0))
            .py(px(14.0))
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex_none()
                    .size(px(18.0))
                    .rounded_full()
                    .bg(gpui::rgb(0x6B6A70))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(brand::cream())
                    .child("i"),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(5.0))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(bold))
                    // A long reason wraps inside the card, on its own line.
                    .child(if turn_on { div().w_full().child(rest) } else { div().child(rest) })
                    .when(turn_on, |this| {
                        this.child(probed(
                            "notify-turn-on",
                            div()
                                .id("notify-turn-on")
                                .cursor_pointer()
                                .text_color(brand::apricot())
                                .hover(|style| style.underline())
                                .child("Turn on")
                                .on_click(cx.listener(|this, _, window, cx| this.turn_on_banners(window, cx))),
                        ))
                    })
                    .when(open, |this| {
                        this.child(probed(
                            "notify-system-settings",
                            div()
                                .id("notify-system-settings")
                                .cursor_pointer()
                                .text_color(brand::apricot())
                                .hover(|style| style.underline())
                                .child("Open System Settings")
                                .on_click(|_, _, cx| cx.open_url("x-apple.systempreferences:com.apple.Notifications-Settings.extension")),
                        ))
                    }),
            );
        // Orca's switches that still apply.
        let more = card(vec![
            switch("notify-enabled", on, "Enable notifications", "macOS banners and the Code tabs' notices. The bell and toasts are always on.", |settings, value| settings.enabled = value, cx),
            switch("notify-dock", settings.dock_badge, "Needs-you count on the Dock icon", "The same number as the bell.", |settings, value| settings.dock_badge = value, cx),
            switch(
                "notify-focused",
                settings.suppress_focused,
                "Suppress while focused",
                "Skip a Code tab's notice while you are looking at it.",
                |settings, value| settings.suppress_focused = value,
                cx,
            ),
            switch("notify-bell-char", settings.terminal_bell, "Terminal bell", "A background terminal emits a bell character.", |settings, value| settings.terminal_bell = value, cx),
        ]);
        let test = div()
            .flex()
            .items_center()
            .gap_3()
            .child(probed(
                "notify-test",
                Button::new("notify-test", "Send test notification").variant(ButtonVariant::Outline).disabled(!on).on_click(cx.listener(|_, _, _, _| {
                    crate::platform::notify("loomfox-test", Notice::Test.title(), "Bots that need you, finish or fail show up like this.", true);
                })),
            ))
            .child(div().text_xs().text_color(theme.muted_foreground).child("Mute a worktree from its row's menu. Banners need the installed app; macOS asks once."));
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(matrix)
            .child(quiet_card)
            .child(per_company)
            .child(permission_card)
            .child(more)
            .child(test)
            .into_any_element()
    }
}
