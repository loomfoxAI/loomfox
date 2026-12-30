//! Use A, per page: one confirm picks the version (as it was shown, by its digest) and makes a
//! task in the design's project for the bot that drew it, with the design, page, version and its
//! comments in the task's description. The task's status then lives in Companies mode; the
//! design is Built once that task is done, read from the task itself.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use loomfox_core::design::records::{self, TaskLink};
use loomfox_core::design::{self, Author, VersionState, asking};

use super::{FG, LINE, MUTED, author_name, hex, prompt};
use crate::data::{CompanyView, DesignView};
use crate::shell::Shell;
use crate::shell::molecules::composer::picker_pill;
use crate::shell::molecules::foxes::fox_badge;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{Page, probed_wide};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::Side;

/// The confirm open for a version: which, as it was when you pressed Use (its digest, and the
/// task's title and description you are shown), and who builds it (yours to change).
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct UseA {
    pub design: String,
    pub page: String,
    pub version: String,
    pub digest: String,
    pub bot: String,
    pub title: String,
    pub brief: String,
}

/// Who builds `version` of `page` unless you choose: the bot Loomfox asked for the version (or,
/// failing that, last asked to draw the page), else [`prompt::default_bot`]. Never the author a
/// version's own file names, which anything can write.
pub(in crate::shell) fn builder(company: &CompanyView, view: &DesignView, page: &str, version: &str) -> Option<String> {
    let hired = |id: &String| prompt::hired(company).iter().any(|fox| fox.id == *id);
    let asks = || view.asks.iter().rev().map(|(ask, _)| ask);
    let for_version = asks().find(|ask| asking::new_versions(&view.design, ask, page).iter().any(|each| each.id == version)).map(|ask| ask.bot.clone());
    let for_page = || asks().find(|ask| ask.pages.iter().any(|asked| asked.page == page)).map(|ask| ask.bot.clone());
    for_version.filter(hired).or_else(|| for_page().filter(hired)).or_else(|| prompt::default_bot(company, Some(&view.design.project)))
}

/// The comments that go with a version's task: the open ones on it and on the page as a whole.
fn its_comments<'a>(view: &'a DesignView, page: &str, version: &str) -> Vec<&'a records::Comment> {
    view.comments().into_iter().filter(|comment| comment.page == page && (comment.version == version || comment.version.is_empty())).collect()
}

impl Shell {
    /// Opens the Use confirm for `version` of `page` on the shown design.
    pub(in crate::shell) fn ds_use_open(&mut self, page: &str, version: &str, cx: &mut Context<Self>) {
        self.use_open(page, version, None, cx);
    }

    /// Opens the Use confirm for `version` of `page` as the canvas showed it: `seen` is the
    /// digest of the content served to it. Content that changed since (or was never shown) is
    /// refused, saying so; the task would build what you saw, or nothing.
    pub(super) fn ds_use_open_seen(&mut self, page: &str, version: &str, seen: Option<String>, cx: &mut Context<Self>) -> bool {
        match seen {
            Some(seen) => self.use_open(page, version, Some(seen), cx),
            None => {
                self.ds.use_error = Some(t!("ds.use_changed").into());
                cx.notify();
                false
            },
        }
    }

    /// Opens the Use confirm; with `seen`, only while the version's content is still that digest.
    fn use_open(&mut self, page: &str, version: &str, seen: Option<String>, cx: &mut Context<Self>) -> bool {
        let Some(company) = self.current_company() else { return false };
        let Page::Design(id) = &self.co.page else { return false };
        let Some(view) = company.designs.iter().find(|view| view.design.id == *id) else { return false };
        let Some(found) = view.design.page(page).and_then(|page| page.version(version)) else { return false };
        if found.state != VersionState::Ready {
            return false;
        }
        let Some(digest) = design::content_digest(found) else { return false };
        if seen.as_ref().is_some_and(|seen| *seen != digest) {
            self.ds.use_error = Some(t!("ds.use_changed").into());
            cx.notify();
            return false;
        }
        let Some(bot) = builder(company, view, page, version) else {
            self.ds.use_error = Some(t!("ds.no_bots").into());
            cx.notify();
            return false;
        };
        let Some(shown) = view.design.page(page) else { return false };
        let comments = its_comments(view, page, version);
        let brief = design::build_brief(&view.design, shown, found, &comments, |author: &Author| author_name(company, author));
        let title = t!("ds.build_title", design = id.clone(), page = page.to_string(), version = found.label.clone()).to_string();
        self.ds.use_a = Some(UseA { design: id.clone(), page: page.into(), version: version.into(), digest, bot, title, brief });
        self.ds.use_menu = false;
        self.ds.use_error = None;
        cx.notify();
        true
    }

    /// Confirms Use: picks the version as it was shown, makes the task you were shown, then
    /// links it. Every step checks the version's content is still what you saw (and, picked
    /// before, what was picked). A task that can't be made leaves the pick, saying why, with
    /// Make the task to try again.
    pub(in crate::shell) fn ds_use_confirm(&mut self, cx: &mut Context<Self>) {
        if self.ds.use_busy {
            return;
        }
        let Some(using) = self.ds.use_a.clone() else { return };
        let Some(company) = self.current_company() else { return };
        let Some(view) = company.designs.iter().find(|view| view.design.id == using.design) else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == view.design.project) else { return };
        if !prompt::hired(company).iter().any(|fox| fox.id == using.bot) {
            return;
        }
        let (path, project_id, project) = (company.path.clone(), project.id.clone(), loomfox_core::Project::open(project.path.clone()));
        self.ds.use_busy = true;
        self.ds.use_error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let changed = || t!("ds.use_changed").to_string();
            // Read again now: the version must still be as you were shown it.
            let made = design::open(&path, &using.design).ok_or_else(changed)?;
            let now = made.page(&using.page).and_then(|page| page.version(&using.version)).and_then(design::content_digest);
            if now.as_deref() != Some(using.digest.as_str()) {
                return Err(changed());
            }
            let kept = records::try_read(&path, &made)?;
            match kept.picked_for(&using.page) {
                Some(pick) if pick.version == using.version && pick.task.is_none() => {
                    if pick.digest != using.digest {
                        return Err(changed());
                    }
                },
                _ => {
                    records::pick(&path, &made, &using.page, &using.version, Author::Person(loomfox_core::fox::GOD.into()), Some(&using.digest))?;
                },
            }
            let new = loomfox_core::task::NewTask { title: using.title.clone(), body: using.brief.clone(), fox: Some(using.bot.clone()), by: Some(loomfox_core::fox::GOD.into()), ..Default::default() };
            let task = loomfox_core::task::create(&project, &new).map_err(|error| t!("ds.task_failed", error = error).to_string())?;
            records::link_task(&path, &made, &using.page, &using.version, &using.digest, TaskLink { project: project_id, key: task.key, id: task.id })
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.ds.use_busy = false;
                match result {
                    Ok(()) => this.ds.use_a = None,
                    Err(error) => this.ds.use_error = Some(error),
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The Use confirm, while open.
    pub(super) fn use_dialog(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let using = self.ds.use_a.as_ref()?;
        let view = company.designs.iter().find(|view| view.design.id == using.design)?;
        let page = view.design.page(&using.page)?;
        let version = page.version(&using.version)?;
        let bot = prompt::bot_name(company, &using.bot);
        let project = super::project_name(company, &view.design.project);
        let comments = its_comments(view, &using.page, &using.version).len();
        // Who builds it: the bot chosen for you, yours to change.
        let face = fox_badge(&bot, company.profile(&using.bot).and_then(|fox| fox.portrait.as_ref()), 18.0);
        let pill = picker_pill("ds-use-bot-pill".to_string(), Some(face), None, bot.clone(), theme);
        let mut menu = DropdownMenu::new(SharedString::from("ds-use-bot-menu"), self.ds.use_menu).side(Side::Top).width(px(220.0)).trigger(pill).on_open_change(cx.listener(|this, open: &bool, _, cx| {
            this.ds.use_menu = *open;
            cx.notify();
        }));
        for each in prompt::hired(company).into_iter().filter(|fox| fox.paused_reason.is_none()) {
            let id = each.id.clone();
            menu = menu.item(MenuItem::new(each.name.clone()).icon(fox_badge(&each.name, each.portrait.as_ref(), 16.0)).radio(using.bot == each.id).on_select(cx.listener(move |this, _, _, cx| this.ds_use_bot(&id, cx))));
        }
        let carries = if comments == 0 { t!("ds.use_carries_design").to_string() } else { t!("ds.use_carries", comments = crate::i18n::count(comments, "ds.comments")).to_string() };
        let title = match &version.title {
            Some(title) => t!("ds.use_title_named", version = version.label.clone(), title = design::one_line(title, design::BRIEF_TITLE_CHARS)).to_string(),
            None => t!("ds.use_title", version = version.label.clone()).to_string(),
        };
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .child(probed("ds-use-bot", menu.into_any_element()))
            .child(div().flex_1())
            .child(probed("ds-use-cancel", Button::new("ds-use-cancel", t!("ds.cancel").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| {
                this.ds.use_a = None;
                this.ds.use_error = None;
                cx.notify();
            }))))
            .child(probed("ds-use-make", Button::new("ds-use-make", t!("ds.make_task").to_string()).size(ButtonSize::Sm).disabled(self.ds.use_busy).on_click(cx.listener(|this, _, _, cx| this.ds_use_confirm(cx)))));
        let error = self.ds.use_error.clone().map(|error| probed_wide("ds-use-error", div().w_full().text_size(px(13.0)).text_color(theme.destructive).child(error)));
        Some(
            Dialog::new("ds-use", true)
                .width(px(460.0))
                .title(title)
                .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                    if !*open {
                        this.ds.use_a = None;
                        this.ds.use_error = None;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(probed_wide("ds-use-line", div().w_full().text_size(px(13.5)).line_height(px(20.0)).text_color(hex(FG)).child(t!("ds.use_line", bot = bot, project = project).to_string())))
                        .child(div().w_full().text_size(px(13.0)).line_height(px(19.0)).text_color(hex(MUTED)).child(carries))
                        // The task exactly as it will be made.
                        .child(probed_wide(
                            "ds-use-brief",
                            div()
                                .id("ds-use-brief")
                                .w_full()
                                .max_h(px(200.0))
                                .overflow_y_scroll()
                                .p(px(10.0))
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(hex(LINE))
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(hex(FG)).child(using.title.clone()))
                                .child(div().text_size(px(12.5)).line_height(px(18.0)).text_color(hex(MUTED)).whitespace_normal().child(using.brief.clone())),
                        ))
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(hex(MUTED)).child(t!("ds.use_status", bot = bot).to_string()))
                        .children(error),
                )
                .footer(footer)
                .into_any_element(),
        )
    }

    /// Chooses `bot` to build the version in the open confirm.
    pub(in crate::shell) fn ds_use_bot(&mut self, bot: &str, cx: &mut Context<Self>) {
        let hired = self.current_company().is_some_and(|company| prompt::hired(company).iter().any(|fox| fox.id == bot && fox.paused_reason.is_none()));
        if let Some(using) = self.ds.use_a.as_mut().filter(|_| hired) {
            using.bot = bot.into();
        }
        self.ds.use_menu = false;
        cx.notify();
    }

    /// Opens the task built for `link`, on its page in Companies mode.
    pub(in crate::shell) fn ds_open_task(&mut self, link: &TaskLink, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.open_task_page(&link.project, &link.key, window, cx);
    }
}
