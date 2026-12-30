//! Use A, per page: one confirm picks the version (as it was shown, by its digest) and makes a
//! task in the design's project for the bot that drew it, with the design, page, version and its
//! comments in the task's description. The task's status then lives in Companies mode; the
//! design is Built once that task is done, read from the task itself.

use gpui::{AnyElement, Context, FontWeight, div, prelude::*, px};
use loomfox_core::design::records::{self, TaskLink};
use loomfox_core::design::{self, Author, VersionState, asking};

use super::{FG, MUTED, author_name, hex, prompt};
use crate::data::{CompanyView, DesignView};
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{Page, probed_wide};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;

/// The confirm open for a version: which, as it was when you pressed Use, and who builds it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct UseA {
    pub design: String,
    pub page: String,
    pub version: String,
    pub digest: String,
    pub bot: String,
}

/// Who builds `version` of `page`: the bot you asked that drew it, else the bot its file names
/// when that one is hired, else whoever draws unless you choose ([`prompt::default_bot`]).
pub(in crate::shell) fn builder(company: &CompanyView, view: &DesignView, page: &str, version: &str) -> Option<String> {
    let hired = |id: &String| prompt::hired(company).iter().any(|fox| fox.id == *id);
    let asked = view.asks.iter().rev().find(|(ask, _)| asking::new_versions(&view.design, ask, page).iter().any(|each| each.id == version)).map(|(ask, _)| ask.bot.clone());
    let named = view.design.page(page).and_then(|page| page.version(version)).and_then(|version| match &version.author {
        Author::Bot(id) => Some(id.clone()),
        _ => None,
    });
    asked.filter(hired).or_else(|| named.filter(hired)).or_else(|| prompt::default_bot(company, Some(&view.design.project)))
}

/// The comments that go with a version's task: the open ones on it and on the page as a whole.
fn its_comments<'a>(view: &'a DesignView, page: &str, version: &str) -> Vec<&'a records::Comment> {
    view.comments().into_iter().filter(|comment| comment.page == page && (comment.version == version || comment.version.is_empty())).collect()
}

impl Shell {
    /// Opens the Use confirm for `version` of `page` on the shown design.
    pub(in crate::shell) fn ds_use_open(&mut self, page: &str, version: &str, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Page::Design(id) = &self.co.page else { return };
        let Some(view) = company.designs.iter().find(|view| view.design.id == *id) else { return };
        let Some(found) = view.design.page(page).and_then(|page| page.version(version)) else { return };
        if found.state != VersionState::Ready {
            return;
        }
        let Some(digest) = design::content_digest(found) else { return };
        let Some(bot) = builder(company, view, page, version) else {
            self.ds.use_error = Some(t!("ds.no_bots").into());
            cx.notify();
            return;
        };
        self.ds.use_a = Some(UseA { design: id.clone(), page: page.into(), version: version.into(), digest, bot });
        self.ds.use_error = None;
        cx.notify();
    }

    /// Confirms Use: picks the version as it was shown, makes the task, then links it. A task
    /// that can't be made leaves the pick, saying why, with Make the task to try again.
    pub(in crate::shell) fn ds_use_confirm(&mut self, cx: &mut Context<Self>) {
        if self.ds.use_busy {
            return;
        }
        let Some(using) = self.ds.use_a.clone() else { return };
        let Some(company) = self.current_company() else { return };
        let Some(view) = company.designs.iter().find(|view| view.design.id == using.design) else { return };
        let (Some(page), Some(project)) = (view.design.page(&using.page), company.projects.iter().find(|project| project.id == view.design.project)) else { return };
        let Some(version) = page.version(&using.version) else { return };
        let comments = its_comments(view, &using.page, &using.version);
        let name = |author: &Author| author_name(company, author);
        let body = design::build_brief(&view.design, page, version, &comments, name);
        let title = t!("ds.build_title", design = view.design.name.clone(), page = page.name.clone(), version = version.label.clone()).to_string();
        let (path, made, project_id, project) = (company.path.clone(), view.design.clone(), project.id.clone(), loomfox_core::Project::open(project.path.clone()));
        let picked_already = view.picked.get(&using.page) == Some(&using.version) && !view.tasks.contains_key(&using.page);
        self.ds.use_busy = true;
        self.ds.use_error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            if !picked_already {
                records::pick(&path, &made, &using.page, &using.version, Author::Person(loomfox_core::fox::GOD.into()), Some(&using.digest))?;
            }
            let new = loomfox_core::task::NewTask { title, body, fox: Some(using.bot.clone()), by: Some(loomfox_core::fox::GOD.into()), ..Default::default() };
            let task = loomfox_core::task::create(&project, &new).map_err(|error| t!("ds.task_failed", error = error).to_string())?;
            records::link_task(&path, &made, &using.page, &using.version, TaskLink { project: project_id, key: task.key, id: task.id })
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
        let carries = if comments == 0 { t!("ds.use_carries_design").to_string() } else { t!("ds.use_carries", comments = crate::i18n::count(comments, "ds.comments")).to_string() };
        let title = match &version.title {
            Some(title) => t!("ds.use_title_named", version = version.label.clone(), title = title.clone()).to_string(),
            None => t!("ds.use_title", version = version.label.clone()).to_string(),
        };
        let footer = div()
            .flex()
            .gap_2()
            .justify_end()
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
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(hex(MUTED)).child(t!("ds.use_status", bot = bot).to_string()))
                        .children(error),
                )
                .footer(footer)
                .into_any_element(),
        )
    }

    /// Opens the task built for `link`, on its page in Companies mode.
    pub(in crate::shell) fn ds_open_task(&mut self, link: &TaskLink, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.open_task_page(&link.project, &link.key, window, cx);
    }
}
