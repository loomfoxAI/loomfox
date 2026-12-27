//! Code mode's Bot profile: the session header's pill, its bot's face and a bot's face or name in
//! the sidebar each open a card beside what was clicked (who the bot is, what it is for, its
//! skills, See full profile), and See full profile opens the bot page in a sheet over Code.
//! Nothing here changes the mode: modes switch only from the top bar.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{AnyElement, Context, FocusHandle, FontWeight, Pixels, SharedString, Window, div, prelude::*, px};
use loomfox_core::Level;

use crate::data::{FoxView, WorktreeRow};
use crate::shell::Shell;
use crate::shell::molecules::foxes::{fox_avatar, fox_badge};
use crate::shell::pages::bot_edit::Leave;
use crate::shell::pages::bot_page::BotTab;
use crate::shell::pages::onboarding::{chalk_button, probed};
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_RIGHT, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize};
use crate::ui::dialog::{Modal, ModalTransition};
use crate::ui::popover::{Align, Popover, Side};

/// The most skills the card lists; the rest are counted.
const CARD_SKILLS: usize = 12;

pub(in crate::shell) struct BotCardUi {
    /// The card open: the session row it was opened from and its bot.
    pub card: Option<(PathBuf, String)>,
    /// What opened it (the pill, the header's face, a sidebar row): the card sits beside it.
    pub anchor: SharedString,
    /// What the bot's SOUL.md says it is for, read when the card opened.
    pub gist: Option<String>,
    /// Each opener's focus: Enter or Space on it opens the card, and focus comes back to it when
    /// the card closes.
    triggers: RefCell<HashMap<SharedString, FocusHandle>>,
    /// See full profile, focused when the card opens.
    pub go: FocusHandle,
    /// The sheet's ×, focused when the sheet opens so Escape reaches it.
    pub close: FocusHandle,
    pub sheet: Option<BotSheet>,
}

/// The full profile open in its sheet.
pub(in crate::shell) struct BotSheet {
    pub fox: String,
    pub company: PathBuf,
    /// The bot page tab Companies had, given back when the sheet closes.
    pub tab: BotTab,
}

impl BotCardUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            card: None,
            anchor: SharedString::default(),
            gist: None,
            triggers: RefCell::default(),
            go: cx.focus_handle(),
            close: cx.focus_handle(),
            sheet: None,
        }
    }

    /// The focus of the opener named `anchor`, made the first time it is drawn.
    fn trigger(&self, anchor: &SharedString, cx: &mut Context<Shell>) -> FocusHandle {
        self.triggers.borrow_mut().entry(anchor.clone()).or_insert_with(|| cx.focus_handle().tab_stop(true)).clone()
    }

    /// The card is open from `anchor` for this row and bot.
    fn open_at(&self, anchor: &str, row: &PathBuf, fox: &str) -> bool {
        self.anchor == anchor && self.card.as_ref().is_some_and(|(path, id)| path == row && id == fox)
    }

    /// The card or the sheet is up (Web pages, native views, hide under them).
    pub fn open(&self) -> bool {
        self.card.is_some() || self.sheet.is_some()
    }
}

/// Text with its `<!-- hints -->` taken out.
fn without_hints(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        rest = match rest[start..].find("-->") {
            Some(end) => &rest[start + end + 3..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// What the bot is for, in its own files: the intro of its SOUL.md (what comes before its first
/// `##` section), else the first paragraph of its instructions (AGENTS.md). Headings and
/// `<!-- hints -->` don't count, so a new bot's starter files say nothing. None: the card shows
/// the role only.
pub(in crate::shell) fn purpose(soul: &str, instructions: &str) -> Option<String> {
    let soul = without_hints(soul);
    let intro = soul.split("\n## ").next().unwrap_or_default();
    let tidy = |text: String| text.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::shell::organisms::chat_cards::soul_gist(intro)
        .or_else(|| crate::shell::organisms::chat_cards::soul_gist(&without_hints(instructions)))
        .map(tidy)
        .filter(|text| !text.is_empty())
}

/// The bot's skills for the card: its own first, then the company's and the globe's, each by
/// name.
pub(in crate::shell) fn card_skills(skills: &[(String, Level)]) -> Vec<(String, bool)> {
    let mut out: Vec<(String, Level)> = skills.to_vec();
    out.sort_by_key(|(name, level)| (!matches!(level, Level::Fox), matches!(level, Level::Globe), name.to_lowercase()));
    out.dedup_by(|a, b| a.0 == b.0);
    out.into_iter().map(|(name, level)| (name, matches!(level, Level::Fox))).collect()
}

impl Shell {
    /// The header's Bot profile pill and the card it opens.
    pub(in crate::shell) fn bot_profile_pill(&self, row: &WorktreeRow, fox: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let profile = self.current_company().and_then(|company| company.profile(fox));
        let name = crate::shell::molecules::foxes::display(profile, fox);
        let portrait = profile.and_then(|p| p.portrait.as_ref());
        let open = self.bot_card.open_at("wt-bot-profile", &row.path, fox);
        let pill = crate::shell::templates::code_mode::header_pill("wt-bot-profile", theme)
            .gap(px(7.0))
            .when(open, |this| this.bg(theme.accent).border_color(brand::fox_orange()))
            .child(fox_badge(&name, portrait, 16.0))
            .child(t!("main.bot_profile"))
            .child(icon(CHEVRON_RIGHT).size(px(14.0)).text_color(theme.muted_foreground))
            .into_any_element();
        self.bot_card_anchor("wt-bot-profile", row.path.clone(), fox, pill, (Side::Bottom, Align::End), px(999.0), theme, cx)
    }

    /// `child` (the pill, a face, a name) opening the bot's card beside it, on a click or on
    /// Enter or Space while it has focus. The click stays its own: a row under it isn't selected.
    /// Focus goes into the card, and back to `child` when Escape closes it.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn bot_card_anchor(
        &self,
        anchor: &str,
        row: PathBuf,
        fox: &str,
        child: AnyElement,
        (side, align): (Side, Align),
        radius: Pixels,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let anchor: SharedString = anchor.to_string().into();
        let profile = self.current_company().and_then(|company| company.profile(fox));
        let open = self.bot_card.open_at(&anchor, &row, fox);
        let trigger = self.bot_card.trigger(&anchor, cx);
        let (path, id, at) = (row.clone(), fox.to_string(), anchor.clone());
        let popover = Popover::new(SharedString::from(format!("{anchor}-card")), open)
            .side(side)
            .align(align)
            .width(px(344.0))
            .padded(false)
            .initial_focus(self.bot_card.go.clone())
            .on_open_change(cx.listener(move |this, open: &bool, window, cx| {
                if *open {
                    this.open_bot_card_at(at.clone(), path.clone(), id.clone(), window, cx);
                } else {
                    this.close_bot_card(window, cx);
                }
            }))
            .trigger(child)
            .when(open, |this| this.children(profile.map(|fox| self.bot_card_body(fox, theme, cx))));
        let (key_path, key_id, key_at) = (row, fox.to_string(), anchor.clone());
        let key_trigger = trigger.clone();
        probed(
            anchor.clone(),
            div()
                .id(SharedString::from(format!("{anchor}-focus")))
                .flex_none()
                .track_focus(&trigger)
                .rounded(radius)
                .focus(|style| style.shadow(vec![crate::ui::popover::box_shadow(brand::fox_orange(), 0.0, 0.0, 2.0)]))
                // A row under it doesn't take the click.
                .on_click(|_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    // Only the opener itself: Enter on See full profile is its own.
                    if !key_trigger.is_focused(window) || event.keystroke.modifiers.modified() {
                        return;
                    }
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        if this.bot_card.card.is_some() {
                            this.close_bot_card(window, cx);
                        } else {
                            this.open_bot_card_at(key_at.clone(), key_path.clone(), key_id.clone(), window, cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .child(popover),
        )
    }

    /// The card: the bot's face, name and role, what it is for, its skills, and See full
    /// profile.
    fn bot_card_body(&self, fox: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let role = fox.role.as_deref().filter(|role| !role.trim().is_empty()).map(crate::shell::organisms::workflow_chat::role_label);
        let skills = card_skills(&fox.skills);
        let more = skills.len().saturating_sub(CARD_SKILLS);
        let chip = |(name, own): (String, bool)| {
            div()
                .flex_none()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .text_xs()
                .text_color(if own { theme.foreground } else { theme.muted_foreground })
                .child(name)
        };
        let skills_part = if skills.is_empty() {
            div().text_sm().text_color(theme.muted_foreground).child(t!("bot_card.no_skills").to_string())
        } else {
            div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .children(skills.into_iter().take(CARD_SKILLS).map(chip))
                .when(more > 0, |this| this.child(div().px_1().py_0p5().text_xs().text_color(theme.muted_foreground).child(t!("bot_card.more", count = more).to_string())))
        };
        let memories = crate::i18n::count(fox.memories.len(), "main.memories");
        // "No skills yet" says it already: no "0 skills" beside it.
        let carries = if fox.skills.is_empty() { memories } else { format!("{} · {memories}", crate::i18n::count(fox.skills.len(), "main.skills")) };
        let id = fox.id.clone();
        div()
            .id("wt-bot-card")
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p_4()
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(fox_avatar(&fox.name, fox.portrait.as_ref(), 44.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(fox.name.clone()))
                            .children(role.map(|role| div().truncate().text_color(theme.muted_foreground).child(role))),
                    ),
            )
            .children(self.bot_card.gist.clone().map(|gist| probed("wt-bot-card-purpose", div().w_full().min_w_0().whitespace_normal().line_height(px(20.0)).line_clamp(6).child(gist))))
            .child(probed("wt-bot-card-skills", div().pt(px(14.0)).border_t_1().border_color(theme.border).w_full().child(skills_part)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).font_features(crate::tokens::fonts::numeric()).child(carries))
                    .child(probed("wt-bot-card-full", {
                        let key_id = id.clone();
                        let go = self.bot_card.go.clone();
                        // The board's white pill, as the bot page's Assign task; Enter or Space opens it too.
                        chalk_button("wt-bot-card-full", t!("bot_card.full_profile").to_string(), cx.listener(move |this, _, window, cx| this.open_bot_sheet(&id, window, cx)))
                            .h(px(30.0))
                            .gap_1()
                            .track_focus(&go)
                            .focus(|style| style.shadow(vec![crate::ui::popover::box_shadow(brand::fox_orange(), 0.0, 0.0, 2.0)]))
                            .child(icon(CHEVRON_RIGHT).size(px(14.0)))
                            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") && !event.keystroke.modifiers.modified() {
                                    this.open_bot_sheet(&key_id, window, cx);
                                    cx.stop_propagation();
                                }
                            }))
                    })),
            )
            .into_any_element()
    }

    pub(in crate::shell) fn open_bot_card_at(&mut self, anchor: SharedString, row: PathBuf, fox: String, window: &mut Window, cx: &mut Context<Self>) {
        self.bot_card.anchor = anchor;
        let dir = self.current_company().and_then(|company| company.profile(&fox)).map(|p| p.path.clone());
        self.bot_card.gist = dir.and_then(|dir| {
            let read = |name: &str| loomfox_core::read_regular(&dir.join(name)).unwrap_or_default();
            purpose(&read("SOUL.md"), &read("AGENTS.md"))
        });
        self.bot_card.card = Some((row, fox));
        // Keys go to the card at once, not to the terminal behind it.
        window.focus(&self.bot_card.go, cx);
        cx.notify();
    }

    /// Closes the card; focus goes back to the pill when it was inside the card (Escape).
    pub(in crate::shell) fn close_bot_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bot_card.card.take().is_none() {
            return;
        }
        let trigger = self.bot_card.triggers.borrow().get(&self.bot_card.anchor).cloned();
        if let Some(trigger) = trigger.filter(|_| self.bot_card.go.is_focused(window) || window.focused(cx).is_none()) {
            window.focus(&trigger, cx);
        }
        cx.notify();
    }

    /// See full profile: the bot page in a sheet over Code, on its Profile tab.
    pub(in crate::shell) fn open_bot_sheet(&mut self, fox: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        self.bot_card.card = None;
        let tab = self.co.worker_tab;
        self.open_bot_page(fox, cx);
        self.co.worker_tab = BotTab::Profile;
        self.bot_card.sheet = Some(BotSheet { fox: fox.to_string(), company, tab });
        window.focus(&self.bot_card.close, cx);
        cx.notify();
    }

    /// Closes the sheet, asking first when the bot has unsaved changes.
    pub(in crate::shell) fn close_bot_sheet(&mut self, cx: &mut Context<Self>) {
        if self.bot_card.sheet.is_none() || self.bot_blocks(Leave::Sheet, cx) {
            return;
        }
        self.drop_bot_sheet(cx);
    }

    /// Takes the sheet away (its changes saved or discarded). Companies gets back the tab it had,
    /// and the draft of the bot its page shows, if that is another bot.
    pub(in crate::shell) fn drop_bot_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.bot_card.sheet.take() else { return };
        self.co.worker_tab = sheet.tab;
        self.co.bot.leave = None;
        if let crate::shell::templates::companies::Page::Worker(parked) = self.co.page.clone()
            && parked != self.co.bot.fox
        {
            self.open_bot_page(&parked, cx);
        }
        // The terminal behind takes the keys again.
        self.refocus = true;
        cx.notify();
    }

    /// Whether the bot page is drawn in Code's sheet now (it leaves out what opens Companies).
    pub(in crate::shell) fn in_bot_sheet(&self) -> bool {
        let here = self.current_company().map(|company| &company.path);
        self.mode == crate::shell::CODE_MODE
            && !self.agent_settings.open
            && self.bot_card.sheet.as_ref().is_some_and(|sheet| sheet.fox == self.co.bot.fox && Some(&sheet.company) == here)
    }

    /// The sheet with the full profile, over Code mode; None when it isn't open here.
    pub(in crate::shell) fn bot_sheet_view(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sheet = self.bot_card.sheet.as_ref()?;
        let company = self.current_company().filter(|company| company.path == sheet.company)?;
        if !self.in_bot_sheet() || self.agent_settings.open {
            return None;
        }
        let viewport = window.viewport_size();
        let page = self.worker_page(company, &sheet.fox, theme, window, cx);
        let panel = div()
            .id("bot-sheet")
            .w(viewport.width - px(128.0))
            .h(viewport.height - px(104.0))
            .flex()
            .flex_col()
            .rounded(px(16.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_lg()
            .overflow_hidden()
            .relative()
            .child(page)
            // Pinned to the panel, so scrolling never takes it away.
            .child(div().absolute().top(px(16.0)).right(px(16.0)).child(self.bot_sheet_close(theme, cx)));
        Some(
            div()
                .child(
                    Modal::new("bot-sheet-modal", true)
                        .scrim_color(gpui::black().opacity(0.6))
                        .transition(ModalTransition::DIALOG_NEW_YORK)
                        // Its menus and dialogs open outside the panel: only Escape and × close it.
                        .close_on_outside_click(false)
                        .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                            if !*open {
                                this.close_bot_sheet(cx);
                            }
                        }))
                        .panel(probed("bot-sheet", panel)),
                )
                // What the page opens, over it: unsaved changes, and with the sidebar hidden (where
                // Code keeps them) the portrait and skills dialogs.
                .child(self.bot_leave_dialog(theme, cx))
                .when(!self.projects.state.view.sidebar, |this| {
                    this.child(self.profile_dialog(theme, cx)).child(self.skills_sheet_dialog(theme, cx))
                })
                .into_any_element(),
        )
    }

    /// After the unsaved-changes question is cancelled, keys go back to the sheet (Escape).
    pub(in crate::shell) fn refocus_bot_sheet(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_bot_sheet() {
            window.focus(&self.bot_card.close, cx);
        }
    }

    /// The sheet's ×, pinned to its top right.
    pub(in crate::shell) fn bot_sheet_close(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        probed(
            "bot-sheet-close",
            Button::new("bot-sheet-close", "")
                .variant(crate::ui::button::ButtonVariant::Ghost)
                .size(ButtonSize::Sm)
                .icon_only()
                .focus_handle(self.bot_card.close.clone())
                .leading(icon(crate::tokens::icons::X).text_color(theme.foreground))
                .on_click(cx.listener(|this, _, _, cx| this.close_bot_sheet(cx))),
        )
    }

    /// The card and the sheet go when the mode, company or globe changes under them.
    pub(in crate::shell) fn reset_bot_card(&mut self, cx: &mut Context<Self>) {
        self.bot_card.card = None;
        self.bot_card.gist = None;
        if self.bot_card.sheet.is_some() {
            self.drop_bot_sheet(cx);
        }
    }

    /// For screenshot runs: opens the card (or with `sheet`, the full profile) for the first bot
    /// whose id or name contains `needle`, selecting one of its sessions; `anchor` says what it
    /// opens beside (`face`: the header's face; else the pill).
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub fn show_bot_card(&mut self, needle: &str, sheet: bool, anchor: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fox) = self.current_company().and_then(|company| {
            company.profiles.iter().find(|p| p.id.contains(needle) || p.name.contains(needle)).map(|p| p.id.clone())
        }) else {
            return;
        };
        let row = self.rows().iter().find(|row| row.fox.as_deref() == Some(fox.as_str())).map(|row| row.path.clone());
        let Some(row) = row else { return };
        self.select_worktree(Some(row.clone()), window, cx);
        if sheet {
            self.open_bot_sheet(&fox, window, cx);
        } else {
            let anchor = if anchor == "face" { "wt-face" } else { "wt-bot-profile" };
            self.open_bot_card_at(anchor.into(), row, fox, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_bot_has_no_purpose() {
        assert_eq!(purpose(&loomfox_core::fox::soul_starter("Iris"), ""), None);
        assert_eq!(purpose(&loomfox_core::fox::soul_starter("Iris"), "\n"), None);
    }

    #[test]
    fn purpose_is_the_souls_intro_without_hints() {
        let soul = "# Fern\n\n<!-- a hint\nover two lines -->\n\nFrontend bot. I build\nthe booking pages.\n\n## Voice\nShort.";
        assert_eq!(purpose(soul, "Other.").as_deref(), Some("Frontend bot. I build the booking pages."));
        assert_eq!(purpose("# Fern\n\nKeeps <!-- not this --> forms usable.", "").as_deref(), Some("Keeps forms usable."));
    }

    #[test]
    fn a_soul_with_only_sections_falls_back_to_the_instructions() {
        let soul = "# Iris\n\n## Personality\nCalm and curious.\n";
        assert_eq!(purpose(soul, "# Rules\n\nOwns the dating app's design system.\n\n- Check contrast.").as_deref(), Some("Owns the dating app's design system."));
        assert_eq!(purpose(soul, ""), None);
    }

    #[test]
    fn card_skills_list_the_bots_own_first() {
        let skills = vec![
            ("brand".to_string(), Level::Company),
            ("zeta".to_string(), Level::Fox),
            ("atlas".to_string(), Level::Globe),
            ("alpha".to_string(), Level::Fox),
        ];
        let names: Vec<(String, bool)> = card_skills(&skills);
        assert_eq!(
            names,
            vec![("alpha".into(), true), ("zeta".into(), true), ("brand".into(), false), ("atlas".into(), false)]
        );
    }
}
