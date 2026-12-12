//! Settings › Notifications and what it governs, after Orca's `NotificationsPane`: system
//! notifications when an agent needs input, finishes or fails and when a tab rings its bell,
//! the Dock's unread count, worktrees muted from their row's menu, and each type's sound.
//! Posting and sounds go through [`crate::platform`], which does nothing off macOS.

use std::path::{Path, PathBuf};
use std::time::Instant;

use gpui::{AnyElement, App, Context, EntityId, FontWeight, Hsla, SharedString, div, prelude::*, px};

use crate::activity::{Notice, SOUND_CHOICES, coalesce_sound, notice_sound, should_notify, sound_for};
use crate::shell::Shell;
use crate::shell::organisms::storage::switch_row;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, CHEVRON_DOWN, PLAY, VOLUME_OFF, X, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::{Align, Side};
use crate::ui_state::{NotificationSettings, NoticeSound};

/// Settings › Notifications' sound picker that is open, and the last notice sound played (for
/// [`coalesce_sound`]).
#[derive(Default)]
pub(in crate::shell) struct NoticeSounds {
    pub menu: Option<SoundType>,
    last: Option<(Instant, Notice)>,
}

/// The board's notification types that have a notice: each has its own sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum SoundType {
    NeedsYou,
    Failures,
    Done,
}

impl SoundType {
    const ALL: [SoundType; 3] = [SoundType::NeedsYou, SoundType::Failures, SoundType::Done];

    fn id(self) -> &'static str {
        match self {
            SoundType::NeedsYou => "needs",
            SoundType::Failures => "failures",
            SoundType::Done => "done",
        }
    }

    fn title(self) -> &'static str {
        match self {
            SoundType::NeedsYou => "Needs you",
            SoundType::Failures => "Failures",
            SoundType::Done => "Done",
        }
    }

    fn line(self) -> &'static str {
        match self {
            SoundType::NeedsYou => "Permission prompts and questions",
            SoundType::Failures => "Runs that end with an error, failed turns",
            SoundType::Done => "Finished turns",
        }
    }

    fn sound(self, settings: &NotificationSettings) -> &NoticeSound {
        match self {
            SoundType::NeedsYou => &settings.needs_you_sound,
            SoundType::Failures => &settings.failures_sound,
            SoundType::Done => &settings.done_sound,
        }
    }

    fn sound_mut(self, settings: &mut NotificationSettings) -> &mut NoticeSound {
        match self {
            SoundType::NeedsYou => &mut settings.needs_you_sound,
            SoundType::Failures => &mut settings.failures_sound,
            SoundType::Done => &mut settings.done_sound,
        }
    }
}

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

    /// A sound picker's choice: saved, and played as a preview.
    fn set_notice_sound(&mut self, kind: SoundType, sound: NoticeSound, cx: &mut Context<Self>) {
        self.notice_sounds.menu = None;
        crate::platform::play_notice_sound(&sound);
        self.change_notifications(cx, |settings| *kind.sound_mut(settings) = sound);
    }

    /// "Add your own…": a sound file for `kind`. Checks pick `LOOMFOX_SCREENSHOT_PICK_SOUND`.
    fn choose_notice_sound(&mut self, kind: SoundType, cx: &mut Context<Self>) {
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

    /// One type's row: its glyph, name and line, and its sound picker (with a play button).
    fn sound_row(&self, kind: SoundType, settings: &NotificationSettings, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let sound = kind.sound(settings).clone();
        let open = self.notice_sounds.menu == Some(kind);
        let (fill, mark): (Hsla, AnyElement) = match kind {
            SoundType::NeedsYou => (brand::fox_orange(), div().text_xs().font_weight(FontWeight::BOLD).child("?").into_any_element()),
            SoundType::Failures => (brand::failed(), icon(X).size(px(12.0)).text_color(brand::ink()).into_any_element()),
            SoundType::Done => (brand::done(), icon(CHECK).size(px(12.0)).text_color(brand::ink()).into_any_element()),
        };
        let glyph = div()
            .flex_none()
            .size(px(18.0))
            .rounded(px(5.0))
            .bg(fill)
            .text_color(brand::ink())
            .flex()
            .items_center()
            .justify_center()
            .child(mark);
        let play = match sound {
            NoticeSound::None => div().flex_none().size(px(20.0)).flex().items_center().justify_center()
                .child(icon(VOLUME_OFF).size(px(12.0)).text_color(theme.muted_foreground))
                .into_any_element(),
            _ => probed(
                format!("notify-sound-play-{}", kind.id()),
                div()
                    .id(SharedString::from(format!("notify-sound-play-{}", kind.id())))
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
            .id(SharedString::from(format!("notify-sound-{}", kind.id())))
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
        let mut menu = DropdownMenu::new(SharedString::from(format!("notify-sound-menu-{}", kind.id())), open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(180.0))
            .trigger(probed(format!("notify-sound-{}", kind.id()), chip))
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
        let picker = div()
            .flex_none()
            .w(px(150.0))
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
            .child(play)
            .child(menu);
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(glyph)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(kind.title()))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(kind.line())),
            )
            .child(picker)
            .into_any_element()
    }

    /// Settings › Notifications: Orca's toggles, each child greyed while notifications are off.
    pub(in crate::shell) fn notifications_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.notification_settings().clone();
        let on = settings.enabled;
        let row = |id: &'static str, value: bool, title: &str, line: &str, set: fn(&mut NotificationSettings, bool), cx: &mut Context<Self>| {
            let element = switch_row(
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
            );
            div().when(!on, |this| this.opacity(0.5)).child(element).into_any_element()
        };
        let card = |rows: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .px_5()
                .py_4()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .children(rows)
        };
        let enable = switch_row(
            "notify-enabled",
            on,
            "Enable notifications",
            "Native system notifications for background events.",
            None,
            theme,
            cx.listener(|this, value: &bool, _, cx| {
                let value = *value;
                this.change_notifications(cx, |settings| settings.enabled = value);
            }),
        );
        let events = vec![
            row(
                "notify-complete",
                settings.task_complete,
                "Agent task complete",
                "A coding agent finishes its turn, or ends with an error (with its exit code when known).",
                |settings, value| settings.task_complete = value,
                cx,
            ),
            row(
                "notify-needs-input",
                settings.needs_input,
                "Agent needs input",
                "A coding agent asks for permission or has a question.",
                |settings, value| settings.needs_input = value,
                cx,
            ),
            row(
                "notify-bell",
                settings.terminal_bell,
                "Terminal bell",
                "A background terminal emits a bell character.",
                |settings, value| settings.terminal_bell = value,
                cx,
            ),
        ];
        let behaviour = vec![
            row(
                "notify-dnd",
                settings.do_not_disturb,
                "Do Not Disturb",
                "Hold every notification until you turn this off. The Loomfox icon in the menu bar has it too.",
                |settings, value| settings.do_not_disturb = value,
                cx,
            ),
            row(
                "notify-dock",
                settings.dock_badge,
                "Unread count on Dock icon",
                "Show how many worktrees have unread activity on the Dock icon. Off by default.",
                |settings, value| settings.dock_badge = value,
                cx,
            ),
            row(
                "notify-sound",
                settings.sound,
                "Sound",
                "Pick a sound per type above · follows macOS volume",
                |settings, value| settings.sound = value,
                cx,
            ),
            row(
                "notify-focused",
                settings.suppress_focused,
                "Suppress while focused",
                "Skip notifications for the tab you are looking at while Loomfox is in front.",
                |settings, value| settings.suppress_focused = value,
                cx,
            ),
        ];
        let header = div()
            .flex()
            .items_center()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().child("Type"))
            .child(div().flex_none().w(px(150.0)).child("Sound"))
            .into_any_element();
        let sound_rows: Vec<AnyElement> =
            std::iter::once(header).chain(SoundType::ALL.into_iter().map(|kind| self.sound_row(kind, &settings, theme, cx))).collect();
        let test = div()
            .flex()
            .items_center()
            .gap_3()
            .child(crate::shell::pages::onboarding::probed(
                "notify-test",
                Button::new("notify-test", "Send test notification")
                    .variant(ButtonVariant::Outline)
                    .disabled(!on)
                    .on_click(cx.listener(|_, _, _, _| {
                        crate::platform::notify("loomfox-test", Notice::Test.title(), "Agents that need you, finish or fail show up like this.", true);
                    })),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Mute a worktree from its row's menu. Notifications need the installed app; macOS asks once."),
            );
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(card(vec![enable]))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Notify me when"))
                    .child(card(events)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Sounds"))
                    .child(div().when(!on || !settings.sound, |this| this.opacity(0.5)).child(card(sound_rows))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Behaviour"))
                    .child(card(behaviour)),
            )
            .child(test)
            .into_any_element()
    }
}
