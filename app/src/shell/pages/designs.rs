//! Companies › Designs: every design in the company (search, project and status filters, a card
//! each), New design, and a design's own page: its pages on the left, each page's versions side
//! by side, and the page's comments on the right. The data is `loomfox_core::design`, read with
//! the company ([`crate::data::DesignView`]); the page reads nothing itself but a shown
//! version's layers, kept until its file changes. New design and the box under a design's
//! versions ask a bot to draw ([`prompt`]); pages it is drawing show it, and an ask that stopped
//! short says so with Retry.
//!
//! Versions show as a read-only outline of their layers (headings, text, fields, buttons), not
//! rendered: the design canvas is a later step. Who drew a version is what its own file says,
//! so a name there carries a tooltip saying Loomfox can't confirm it, and a person is never shown
//! as you; only comments, which are Loomfox's own records, can say "You". Shown only while [`crate::data::designs_on`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use gpui::{AnyElement, App, Context, Div, Entity, FontWeight, Hsla, Subscription, Window, div, prelude::*, px, relative};
use loomfox_core::design::asking::{self, State};
use loomfox_core::design::{self, Author, Layer, Status, Version, VersionState};

use crate::data::{CompanyView, DesignView};
use crate::shell::Shell;
use crate::shell::molecules::foxes::{fox_badge, you_avatar};
use crate::shell::pages::onboarding::probed;
use crate::ui::tooltip::Tooltip;
use crate::shell::templates::companies::{PAGE_X, Page, page_scroll, probed_wide};
use crate::tokens::brand;
use crate::tokens::fonts;
use crate::tokens::icons::{CHEVRON_RIGHT, PLUS, SEARCH, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::{InputEvent, TextInput};

mod comments;
mod prompt;
mod transfer;
mod use_a;

// The boards' colors that the theme has no slot for.
const FG: u32 = 0xF6F5F4;
const MUTED: u32 = 0xAAA9AD;
const DIM: u32 = 0x8D8C90;
const LINE: u32 = 0x303032;
const CARD: u32 = 0x161618;
const FIELD: u32 = 0x0B0B0C;
const SEG_TRACK: u32 = 0x141416;
const SEG_ON: u32 = 0x2A2A2D;
const HOVER: u32 = 0x1A1A1C;
const PAPER: u32 = 0xFBF8F2;
const INK: u32 = 0x1A1A1C;
const INK_SOFT: u32 = 0x6F6E72;
const PAPER_LINE: u32 = 0xDEDAD2;
const GREEN: u32 = 0x2F7A64;
const ORANGE: u32 = 0xFF9A4B;
const BLUE: u32 = 0x8AB4FF;
const CREAM: u32 = 0xFFF5DF;
const SKELETON: u32 = 0x232326;
const DASH: u32 = 0x3A3A3D;
/// How many layers a version's outline shows.
const OUTLINE_ROWS: usize = 14;
/// A version column's width on a design's page.
const VERSION_W: f32 = 260.0;

fn hex(value: u32) -> Hsla {
    gpui::rgb(value).into()
}

/// A version's layers, with its document's time when they were read.
type Outline = (Option<SystemTime>, Rc<Vec<Layer>>);

/// Companies › Designs' state.
pub(in crate::shell) struct DesignsUi {
    search: Entity<TextInput>,
    /// The project filter, by project id; None: every project.
    project: Option<String>,
    /// The status filter; None: any status.
    status: Option<Status>,
    /// The design what follows belongs to, by its company's folder and its id (ids repeat
    /// across companies): drafts, menus and the Use confirm are one design's.
    design: Option<(PathBuf, String)>,
    /// The page open on a design's page, by its id; None (or one that is gone): the first.
    pub page: Option<String>,
    /// The prompt box: on New design, and under a design's versions.
    ask: prompt::Asking,
    /// The Comments panel: the new comment's box, the open reply box, resolved threads shown.
    comment: comments::Commenting,
    /// The Use confirm, while open; whether its task is being made; why it failed.
    use_a: Option<use_a::UseA>,
    use_busy: bool,
    /// The Use confirm's bot menu is open.
    use_menu: bool,
    use_error: Option<String>,
    /// Import and Export on a design's page.
    transfer: transfer::Transfer,
    /// What was last marked seen (design, page, ids), so a page is marked once per change.
    seen_marked: RefCell<Option<(String, String, Vec<String>)>>,
    /// Each shown version's layers, by its document, with the document's time when read.
    outlines: RefCell<HashMap<PathBuf, Outline>>,
    _search: Subscription,
}

impl DesignsUi {
    pub(in crate::shell) fn new(cx: &mut Context<Shell>) -> Self {
        let search = cx.new(|cx| TextInput::new(cx).placeholder(t!("ds.search").to_string()).bare());
        let _search = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change(_) = event {
                cx.notify();
            }
        });
        Self {
            search,
            project: None,
            status: None,
            design: None,
            page: None,
            ask: prompt::Asking::new(cx),
            comment: comments::Commenting::new(cx),
            use_a: None,
            use_busy: false,
            use_menu: false,
            use_error: None,
            transfer: transfer::Transfer::default(),
            seen_marked: RefCell::new(None),
            outlines: RefCell::new(HashMap::new()),
            _search,
        }
    }
}

/// The status filter's choices, in order.
const STATUSES: [Option<Status>; 4] = [None, Some(Status::Exploring), Some(Status::Picked), Some(Status::Built)];

fn status_label(status: Option<Status>) -> String {
    match status {
        None => t!("ds.any_status").into(),
        Some(Status::Exploring) => t!("ds.exploring").into(),
        Some(Status::Picked) => t!("ds.picked").into(),
        Some(Status::Built) => t!("ds.built").into(),
    }
}

/// A design's status as a pill: Exploring orange, Picked blue, Built cream.
fn status_pill(status: Status) -> Div {
    let color = match status {
        Status::Exploring => ORANGE,
        Status::Picked => BLUE,
        Status::Built => CREAM,
    };
    div()
        .flex_none()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .border_1()
        .border_color(hex(color).opacity(0.5))
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hex(color))
        .child(status_label(Some(status)))
}

/// A page's serif title, as the boards draw it.
fn page_title(text: String) -> Div {
    div().text_size(px(32.0)).line_height(px(34.0)).font_family(fonts::headline()).text_color(brand::done()).child(text)
}

/// The project's name, else its id.
fn project_name(company: &CompanyView, id: &str) -> String {
    company.projects.iter().find(|project| project.id == id).map(|project| project.name.clone()).unwrap_or_else(|| id.to_string())
}

/// Whether `view` passes the search: its name or its project's name holds `query`.
fn matches(company: &CompanyView, view: &DesignView, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || view.design.name.to_lowercase().contains(&query)
        || project_name(company, &view.design.project).to_lowercase().contains(&query)
}

/// Who a version says drew it: a bot's name, "Someone in Terminal" for a person, or "Imported";
/// None when nothing says. The flag is true when the name is only the version's own word (a bot
/// or a person), so it is shown with [`unverified_name`]'s tooltip. Never "You": the version's
/// own file says it, not Loomfox.
pub(in crate::shell) fn drawn_by(company: &CompanyView, author: &Author) -> Option<(String, bool)> {
    match author {
        Author::Bot(id) => Some((company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone()), true)),
        Author::Person(_) => Some((t!("ds.someone_in_terminal").into(), true)),
        Author::Imported => Some((t!("ds.imported").into(), false)),
        Author::Unknown => None,
    }
}

/// A name from a version's own file: `name` styled by the caller, with a tooltip saying Loomfox
/// can't confirm it when `unverified`.
fn unverified_name(id: impl Into<gpui::ElementId>, name: Div, unverified: bool) -> AnyElement {
    if unverified {
        Tooltip::new(id, t!("ds.unverified_tip").to_string()).trigger(name).into_any_element()
    } else {
        name.into_any_element()
    }
}

/// Who wrote a comment or a reply, by name, from Loomfox's own records: you are "You".
fn author_name(company: &CompanyView, author: &Author) -> String {
    match author {
        Author::Person(id) if id == loomfox_core::fox::GOD => t!("ds.you").into(),
        Author::Bot(id) => company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone()),
        Author::Person(id) => id.clone(),
        Author::Imported => t!("ds.imported").into(),
        Author::Unknown => t!("ds.someone").into(),
    }
}

/// Who wrote a comment or a reply, from Loomfox's own records: you are "You".
fn comment_author(company: &CompanyView, author: &Author, theme: &Theme) -> (String, AnyElement) {
    match author {
        Author::Person(id) if id == loomfox_core::fox::GOD => (t!("ds.you").into(), you_avatar(16.0, theme)),
        Author::Bot(id) => {
            let fox = company.profile(id);
            let name = fox.map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone());
            let face = fox_badge(&name, fox.and_then(|fox| fox.portrait.as_ref()), 16.0);
            (name, face)
        },
        Author::Person(id) => (id.clone(), fox_badge(id, None, 16.0)),
        Author::Imported => (t!("ds.imported").into(), div().into_any_element()),
        Author::Unknown => (t!("ds.someone").into(), div().into_any_element()),
    }
}

/// "5m ago" for an RFC 3339 time; empty when it doesn't read.
fn ago(stamp: &str) -> String {
    loomfox_core::time::parse_rfc3339(stamp).map(|at| crate::i18n::ago(at, loomfox_core::time::now_secs())).unwrap_or_default()
}

/// "booking · 2 pages · 3 versions · 4 comments": the card's facts, the counts above zero
/// (pages only when there are more than one).
pub(in crate::shell) fn card_facts(company: &CompanyView, view: &DesignView) -> String {
    let versions: usize = view.design.pages.iter().map(|page| page.versions.len()).sum();
    let comments = view.comments().len();
    let mut facts = vec![project_name(company, &view.design.project)];
    if view.design.pages.len() > 1 {
        facts.push(crate::i18n::count(view.design.pages.len(), "ds.pages"));
    }
    facts.push(if versions == 0 { t!("ds.no_versions").into() } else { crate::i18n::count(versions, "ds.versions") });
    if comments > 0 {
        facts.push(crate::i18n::count(comments, "ds.comments"));
    }
    facts.join(" · ")
}

/// "Drawn by Fern · 2h ago" from the newest version, or "Made 2h ago", as the text before the
/// name, the name with whether it is only the version's word, and the text after it.
pub(in crate::shell) fn card_when(company: &CompanyView, view: &DesignView) -> (String, Option<(String, bool)>, String) {
    let newest = view.design.pages.iter().flat_map(|page| &page.versions).max_by(|a, b| a.created.cmp(&b.created));
    match newest {
        Some(version) => match drawn_by(company, &version.author) {
            Some(who) => {
                // Split the sentence at the name, so each language keeps its own word order.
                let line = t!("ds.drawn_by", who = "\u{1}", ago = ago(&version.created)).to_string();
                let (before, after) = line.split_once('\u{1}').unwrap_or((line.as_str(), ""));
                (before.to_string(), Some(who), after.to_string())
            },
            None => (t!("ds.made", ago = ago(&version.created)).into(), None, String::new()),
        },
        None => (t!("ds.made", ago = ago(&view.design.created)).into(), None, String::new()),
    }
}

/// The task a design's card links to: the first page's (in order) whose current pick has one,
/// with whether it is done.
fn card_task(view: &DesignView) -> Option<(loomfox_core::design::records::TaskLink, bool)> {
    view.design.pages.iter().find_map(|page| view.tasks.get(&page.id).cloned())
}

/// "from #general": where the design was asked for, when it says.
fn asked_in(company: &CompanyView, view: &DesignView) -> Option<String> {
    let from = view.design.created_from.as_ref()?;
    Some(match from.kind.as_str() {
        "channel" => t!("ds.from_channel", name = from.id).into(),
        "dm" => {
            let name = company.profile(&from.id).map(|fox| fox.name.clone()).unwrap_or_else(|| from.id.clone());
            t!("ds.from_dm", name = name).into()
        },
        _ => t!("ds.from_task", id = from.id).into(),
    })
}

/// The page shown of `view`: the one asked for while it is there, else the first.
fn shown_page<'a>(view: &'a DesignView, asked: Option<&str>) -> Option<&'a design::Page> {
    asked.and_then(|id| view.design.page(id)).or_else(|| view.design.pages.first())
}

impl Shell {
    /// Companies › Designs: the header, search and filters, and a card per design.
    pub(in crate::shell) fn designs_page(&self, company: &CompanyView, cx: &mut Context<Self>) -> AnyElement {
        let query = self.ds.search.read(cx).text();
        let shown: Vec<&DesignView> = company
            .designs
            .iter()
            .filter(|view| self.ds.project.as_ref().is_none_or(|project| view.design.project == *project))
            .filter(|view| self.ds.status.is_none_or(|status| view.status == Some(status)))
            .filter(|view| matches(company, view, &query))
            .collect();

        let header = div()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(20.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(page_title(t!("ds.title").into()))
                    .child(div().text_size(px(13.5)).text_color(hex(MUTED)).child(t!("ds.subtitle", company = company.name).to_string())),
            )
            .child(probed(
                "ds-new",
                div()
                    .id("ds-new")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .h(px(34.0))
                    .px(px(14.0))
                    .rounded_full()
                    .bg(hex(FG))
                    .text_color(hex(FIELD))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|style| style.opacity(0.9))
                    .child(icon(PLUS).size(px(13.0)).text_color(hex(FIELD)))
                    .child(t!("ds.new").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.open_new_design(window, cx))),
            ));

        let mut body = div().flex().flex_col().gap(px(20.0)).child(header);
        if company.designs.is_empty() {
            body = body.child(probed(
                "ds-empty",
                div()
                    .max_w(px(560.0))
                    .pt(px(24.0))
                    .text_size(px(14.0))
                    .line_height(px(22.0))
                    .text_color(hex(MUTED))
                    .child(t!("ds.empty").to_string()),
            ));
        } else {
            body = body.child(self.designs_toolbar(company, cx));
            if shown.is_empty() {
                body = body.child(probed("ds-no-match", div().text_size(px(14.0)).text_color(hex(MUTED)).child(t!("ds.no_match").to_string())));
            } else {
                let cards: Vec<AnyElement> = shown.into_iter().enumerate().map(|(ix, view)| self.design_card(ix, company, view, cx)).collect();
                body = body.child(div().w_full().grid().grid_cols(3).gap(px(16.0)).children(cards));
            }
        }
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(page_scroll("designs-scroll", body))
            .into_any_element()
    }

    /// The search box, a chip per project with designs, and the status switch.
    fn designs_toolbar(&self, company: &CompanyView, cx: &mut Context<Self>) -> AnyElement {
        let search = probed(
            "ds-search",
            div()
                .flex_1()
                .min_w(px(180.0))
                .max_w(px(320.0))
                .h(px(36.0))
                .flex()
                .items_center()
                .gap_2()
                .px(px(12.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(hex(LINE))
                .bg(hex(FIELD))
                .child(icon(SEARCH).size(px(14.0)).text_color(hex(DIM)))
                .child(div().flex_1().min_w_0().child(self.ds.search.clone())),
        );
        let mut projects: Vec<String> = Vec::new();
        for view in &company.designs {
            if !projects.contains(&view.design.project) {
                projects.push(view.design.project.clone());
            }
        }
        let mut chips: Vec<(String, Option<String>)> = vec![(t!("ds.all_projects").into(), None)];
        chips.extend(projects.into_iter().map(|id| (project_name(company, &id), Some(id))));
        let project_seg = segments(
            "ds-project",
            chips.iter().map(|(label, id)| (label.clone(), self.ds.project == *id)).collect(),
            chips.into_iter().map(|(_, id)| id).collect(),
            |this, id| this.ds.project = id,
            cx,
        );
        let status_seg = segments(
            "ds-status",
            STATUSES.iter().map(|status| (status_label(*status), self.ds.status == *status)).collect(),
            STATUSES.to_vec(),
            |this, status| this.ds.status = status,
            cx,
        );
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(search)
            .child(div().flex_none().child(project_seg))
            .child(div().flex_none().ml_auto().child(status_seg))
            .into_any_element()
    }

    /// A design's card: a picture of its versions, its name and status, then its facts.
    fn design_card(&self, ix: usize, company: &CompanyView, view: &DesignView, cx: &mut Context<Self>) -> AnyElement {
        let id = view.design.id.clone();
        let versions = view.design.pages.first().map_or(0, |page| page.versions.len());
        let faces: Vec<AnyElement> = {
            let mut bots: Vec<&str> = Vec::new();
            for version in view.design.pages.iter().flat_map(|page| &page.versions) {
                if let Author::Bot(bot) = &version.author
                    && !bots.contains(&bot.as_str())
                {
                    bots.push(bot);
                }
            }
            bots.into_iter()
                .take(3)
                .filter_map(|bot| company.profile(bot))
                .map(|fox| fox_badge(&fox.name, fox.portrait.as_ref(), 18.0))
                .collect()
        };
        let status = match view.status {
            Some(status) => status_pill(status).into_any_element(),
            None => div().flex_none().text_size(px(12.0)).text_color(hex(DIM)).child(t!("ds.unreadable").to_string()).into_any_element(),
        };
        probed_wide(
            format!("ds-card-{ix}"),
            div()
                .id(("ds-card", ix))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .rounded(px(12.0))
                .border_1()
                .border_color(hex(LINE))
                .bg(hex(CARD))
                .overflow_hidden()
                .cursor_pointer()
                .hover(|style| style.border_color(hex(0x4A4A4E)))
                .child(thumbnail(versions))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .px(px(14.0))
                        .py(px(12.0))
                        .border_t_1()
                        .border_color(hex(LINE))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().min_w_0().truncate().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(FG)).child(view.design.name.clone()))
                                .child(status),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .children((!faces.is_empty()).then(|| div().flex().flex_none().gap(px(2.0)).children(faces)))
                                .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).text_color(hex(MUTED)).child(card_facts(company, view))),
                        )
                        .child({
                            let (before, who, after) = card_when(company, view);
                            div()
                                .flex()
                                .min_w_0()
                                .text_size(px(12.5))
                                .text_color(hex(DIM))
                                .child(div().flex_none().whitespace_nowrap().child(before))
                                .children(who.map(|(name, unverified)| {
                                    probed(format!("ds-card-who-{ix}"), unverified_name(("ds-card-who", ix), div().min_w_0().truncate().child(name), unverified))
                                }))
                                .child(div().flex_none().whitespace_nowrap().child(after))
                        })
                        .children(card_task(view).map(|(link, done)| {
                            let name = link.id.clone().unwrap_or_else(|| format!("#{}", link.key));
                            let text = if done { t!("ds.built_in", task = name) } else { t!("ds.card_task", task = name) };
                            div().flex().child(probed(
                                format!("ds-card-task-{ix}"),
                                div()
                                    .id(("ds-card-task", ix))
                                    .text_size(px(12.5))
                                    .text_color(hex(BLUE))
                                    .cursor_pointer()
                                    .hover(|style| style.underline())
                                    .child(text.to_string())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.ds_open_task(&link, window, cx);
                                    })),
                            ))
                        })),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.open_design(id.clone(), cx))),
        )
    }

    /// Opens design `id` on its first page.
    pub(in crate::shell) fn open_design(&mut self, id: String, cx: &mut Context<Self>) {
        self.ds.page = None;
        self.ds.ask.reset();
        self.ds.comment.reset();
        self.ds.use_a = None;
        self.ds.design = self.current_company().map(|company| (company.path.clone(), id.clone()));
        self.go(Page::Design(id), cx);
    }

    /// Before drawing: the design shown now (Companies' design page, or the Design tab in front)
    /// gets the boxes, menus and Use confirm to itself. Another design's drafts are cleared, so
    /// nothing typed for one is sent to the next.
    pub(in crate::shell) fn ds_attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.shown_design_key(cx) else { return };
        if self.ds.design.as_ref() == Some(&key) {
            return;
        }
        self.ds.page = None;
        self.ds.ask.reset();
        self.ds.comment.reset();
        self.ds.use_a = None;
        self.ds.use_menu = false;
        self.ds.use_error = None;
        self.ds.transfer = Default::default();
        for input in [self.ds.ask.input.text.clone(), self.ds.comment.input.text.clone()] {
            input.update(cx, |input, cx| input.set_text("", window, cx));
        }
        self.ds.design = Some(key);
    }

    /// What a Design tab of `tab` shows, as a number that changes when that does: what was read,
    /// where you are, the design's boxes and menus, and the minute (for "2 min ago" and a
    /// stalled drawing). The boxes' text and focus redraw the tab on their own.
    pub(in crate::shell) fn design_stamp(&self, tab: gpui::EntityId) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let front = self.active_tab().and_then(|open| open.design()).map(|view| view.entity_id());
        (self.loads.applied(), self.company, self.mode, front == Some(tab), &self.ds.design, &self.ds.page).hash(&mut hasher);
        self.ds.ask.stamp(&mut hasher);
        self.ds.comment.stamp(&mut hasher);
        self.ds.transfer.hash(&mut hasher);
        (self.ds.use_a.as_ref().map(|using| (&using.design, &using.page, &using.version, &using.bot)), self.ds.use_busy, self.ds.use_menu, &self.ds.use_error).hash(&mut hasher);
        (loomfox_core::time::now_secs() / 60).hash(&mut hasher);
        hasher.finish()
    }

    /// New design: what to design first, its name later (the bot drawing it names it). The
    /// only project, or the one the library is narrowed to, else the first, is picked already.
    pub(in crate::shell) fn open_new_design(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ds.ask.reset();
        let project = self.current_company().and_then(|company| {
            let visible: Vec<_> = company.projects.iter().filter(|project| !project.hidden).collect();
            self.ds.project.clone().filter(|id| visible.iter().any(|project| project.id == *id)).or_else(|| visible.first().map(|project| project.id.clone()))
        });
        self.ds.ask.project = project;
        let handle = gpui::Focusable::focus_handle(self.ds.ask.input.text.read(cx), cx);
        window.focus(&handle, cx);
        self.go(Page::NewDesign, cx);
    }

    /// A design's page: Designs › its name, its pages, the shown page's versions side by side
    /// and that page's comments.
    pub(in crate::shell) fn design_page(&self, company: &CompanyView, id: &str, theme: &Theme, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let back = back_link(cx);
        self.design_view(company, id, Some(back), true, theme, cx)
    }

    /// A Design tab in Code mode: the same view, with no way back to Companies › Designs (modes
    /// change only from the top bar).
    /// `live`: the tab in front, which has the ask box, comments and Use; a Design tab showing
    /// beside it in another pane shows the design alone until you click it.
    /// A tab drawn for another company than the one shown (its row moved, say) draws nothing:
    /// it never shows this company's design of the same id, nor its drafts.
    pub(in crate::shell) fn design_tab_body(&self, company: &std::path::Path, id: &str, live: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        match self.current_company().filter(|current| current.path == company) {
            Some(current) => self.design_view(current, id, None, live, theme, cx),
            None => div().into_any_element(),
        }
    }

    /// The design that is open: the Design tab in front in Code mode, else Companies' design page.
    /// Only ever one of the company shown: a Design tab of another company is none.
    pub(in crate::shell) fn shown_design_id(&self, cx: &App) -> Option<String> {
        self.shown_design_key(cx).map(|(_, id)| id)
    }

    /// [`Self::shown_design_id`] with its company's folder: what the Designs state is keyed by.
    pub(in crate::shell) fn shown_design_key(&self, cx: &App) -> Option<(PathBuf, String)> {
        let company = self.current_company()?.path.clone();
        if self.mode == crate::shell::CODE_MODE {
            let view = self.active_tab()?.design()?.read(cx);
            return (view.company() == company).then(|| (company, view.design().to_string()));
        }
        match &self.co.page {
            Page::Design(id) => Some((company, id.clone())),
            _ => None,
        }
    }

    fn design_view(&self, company: &CompanyView, id: &str, back: Option<AnyElement>, live: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = company.designs.iter().find(|view| view.design.id == id) else {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .px(px(PAGE_X))
                .pt(px(20.0))
                .children(back.map(|back| div().flex().child(back)))
                .child(probed("ds-gone", div().text_size(px(14.0)).text_color(hex(MUTED)).child(t!("ds.gone").to_string())))
                .into_any_element();
        };
        let page = shown_page(view, self.ds.page.as_deref());
        self.mark_seen(company, view, page, cx);
        let mut facts = vec![project_name(company, &view.design.project)];
        if view.design.pages.len() > 1 {
            facts.push(crate::i18n::count(view.design.pages.len(), "ds.pages"));
        }
        facts.extend(asked_in(company, view));
        let header = div()
            .flex_none()
            .px(px(PAGE_X))
            .pt(px(14.0))
            .pb(px(14.0))
            .border_b_1()
            .border_color(hex(LINE))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(back.map(|back| div().flex().child(back)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .min_w_0()
                    .child(probed("ds-name", div().flex_none().text_size(px(20.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(FG)).child(view.design.name.clone())))
                    .children(view.status.map(status_pill))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).text_color(hex(MUTED)).child(facts.join(" · ")))
                    .child(self.ds_transfer_buttons(view, page, cx)),
            );
        let records_error = view.records.as_ref().err().map(|error| {
            probed("ds-records-error", div().px(px(PAGE_X)).py(px(8.0)).text_sm().text_color(theme.destructive).child(t!("ds.records_error", error = error).to_string()))
        });
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .children(self.ds_transfer_note(view, theme))
            .children(records_error)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.design_pages(company, view, page, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .bg(hex(FIELD))
                            .child(self.design_versions(company, view, page, cx))
                            .when(live, |this| this.child(div().flex_none().flex().justify_center().px(px(24.0)).pb(px(18.0)).child(div().w_full().max_w(px(680.0)).child(self.design_ask_box(company, Some(view), page, theme, cx))))),
                    )
                    .when(live, |this| this.child(self.design_comments(company, view, page, theme, cx))),
            )
            // Only over the design it is for.
            .children(self.ds.use_a.as_ref().filter(|using| live && using.design == id).and_then(|_| self.use_dialog(company, theme, cx)))
            .into_any_element()
    }

    /// Marks what is new on the shown page seen, once per change, after this frame.
    fn mark_seen(&self, company: &CompanyView, view: &DesignView, page: Option<&design::Page>, cx: &mut Context<Self>) {
        let Some(page) = page else { return };
        let Some(new) = view.unseen.get(&page.id) else { return };
        let key = (view.design.id.clone(), page.id.clone(), new.clone());
        if self.ds.seen_marked.borrow().as_ref() == Some(&key) {
            return;
        }
        *self.ds.seen_marked.borrow_mut() = Some(key);
        let (path, made, page, ids) = (company.path.clone(), view.design.clone(), page.id.clone(), new.clone());
        cx.spawn(async move |this, cx| {
            if loomfox_core::design::records::mark_seen(&path, &made, &page, &ids).is_ok() {
                let _ = this.update(cx, |this, cx| this.reload(cx));
            }
        })
        .detach();
    }

    /// The design's pages, in order: a picture, the name and its versions; the shown one lit.
    fn design_pages(&self, company: &CompanyView, view: &DesignView, shown: Option<&design::Page>, cx: &mut Context<Self>) -> AnyElement {
        let comments = view.comments();
        let rows: Vec<AnyElement> = view
            .design
            .pages
            .iter()
            .enumerate()
            .map(|(ix, page)| {
                let on = shown.is_some_and(|shown| shown.id == page.id);
                let line = page_line(company, view, page);
                let open = comments.iter().filter(|comment| comment.page == page.id).count();
                // New to you: an orange dot until you open the page.
                let new = !on && view.unseen.contains_key(&page.id);
                let id = page.id.clone();
                probed(
                    format!("ds-page-{ix}"),
                    div()
                        .id(("ds-page", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .when(on, |this| this.bg(hex(SEG_ON)))
                        .when(!on, |this| this.hover(|style| style.bg(hex(HOVER))))
                        .child(page_glyph())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(hex(FG)).child(page.name.clone()))
                                .child(div().truncate().text_size(px(12.0)).text_color(hex(MUTED)).child(line)),
                        )
                        .children((open > 0).then(|| {
                            div().flex_none().text_size(px(12.0)).font_features(fonts::numeric()).text_color(hex(MUTED)).child(open.to_string())
                        }))
                        .children(new.then(|| probed(format!("ds-page-new-{ix}"), div().flex_none().size(px(8.0)).rounded_full().bg(hex(ORANGE)))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ds.page = Some(id.clone());
                            this.ds.comment.reset();
                            cx.notify();
                        })),
                )
            })
            .collect();
        div()
            .id("ds-pages")
            .flex_none()
            .w(px(220.0))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(hex(LINE))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(rows)
            .into_any_element()
    }

    /// The shown page's versions side by side, each as an outline of its layers; above them what
    /// the latest ask on the page came to, and a waiting column for each version still to come.
    fn design_versions(&self, company: &CompanyView, view: &DesignView, page: Option<&design::Page>, cx: &mut Context<Self>) -> AnyElement {
        let area = div().id("ds-versions").flex_1().min_h_0().w_full().overflow_scroll();
        let Some(page) = page else { return area.into_any_element() };
        let latest = view.asks.iter().rev().find(|(ask, _)| ask.pages.iter().any(|asked| asked.page == page.id));
        let note = latest.and_then(|(ask, state)| {
            let (text, retry) = prompt::ask_note(company, ask, state)?;
            let color = if retry { ORANGE } else { MUTED };
            Some(probed(
                "ds-ask-note",
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(24.0))
                    .pt(px(18.0))
                    .child(div().text_size(px(13.5)).text_color(hex(color)).child(text))
                    .children(retry.then(|| prompt::retry_button(view.design.id.clone(), ask.id.clone(), cx))),
            ))
        });
        // The versions live asks are drawing, with who, and how many more each is to bring.
        let mut drawing_by: HashMap<&str, &str> = HashMap::new();
        let mut waiting: Vec<&str> = Vec::new();
        for (ask, _) in view.live_on(&page.id) {
            let new = asking::new_versions(&view.design, ask, &page.id);
            let drawing: Vec<&Version> = new.iter().copied().filter(|version| version.state == VersionState::Drawing).collect();
            for version in &drawing {
                drawing_by.insert(version.id.as_str(), ask.bot.as_str());
            }
            let more = (ask.count as usize).saturating_sub(asking::came(&view.design, ask, &page.id) + drawing.len());
            waiting.extend(std::iter::repeat_n(ask.bot.as_str(), more));
        }
        if page.versions.is_empty() && waiting.is_empty() {
            return area
                .children(note)
                .child(probed("ds-page-empty", div().p(px(24.0)).max_w(px(460.0)).text_size(px(14.0)).line_height(px(22.0)).text_color(hex(MUTED)).child(t!("ds.page_empty").to_string())))
                .into_any_element();
        }
        let picked = view.picked.get(&page.id);
        let stale = view.stale.get(&page.id);
        let now = loomfox_core::time::now_secs();
        let mut columns: Vec<AnyElement> = page
            .versions
            .iter()
            .enumerate()
            .map(|(ix, version)| {
                let title = match &version.title {
                    Some(title) => format!("{} · {title}", version.label),
                    None => version.label.clone(),
                };
                let stalled = stalled(view, &page.id, version, now);
                let built = picked == Some(&version.id) && view.tasks.get(&page.id).is_some_and(|(_, done)| *done);
                let tag = if built {
                    Some((t!("ds.built").to_string(), CREAM))
                } else if picked == Some(&version.id) {
                    Some((t!("ds.picked").to_string(), BLUE))
                } else if stale == Some(&version.id) {
                    Some((t!("ds.changed_since").to_string(), ORANGE))
                } else if version.state == VersionState::Drawing && !stalled {
                    Some((t!("ds.drawing_tag").to_string(), ORANGE))
                } else {
                    None
                };
                let who = drawn_by(company, &version.author);
                probed(
                    format!("ds-version-{ix}"),
                    div()
                        .flex_none()
                        .w(px(VERSION_W))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w_0()
                                .child(div().flex_none().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(FG)).child(title))
                                .children(who.map(|(name, unverified)| {
                                    let name = div().min_w_0().truncate().text_size(px(12.5)).text_color(hex(MUTED)).child(name);
                                    div().flex_1().min_w_0().flex().child(probed(format!("ds-version-who-{ix}"), unverified_name(("ds-version-who", ix), name, unverified)))
                                }))
                                .children(tag.map(|(word, color)| {
                                    div().flex_none().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(hex(color)).child(word)
                                })),
                        )
                        .child(self.version_sheet(version, picked == Some(&version.id), stalled))
                        .children(self.use_row(company, view, &page.id, version, ix, cx)),
                )
            })
            .collect();
        columns.extend(waiting.into_iter().enumerate().map(|(ix, bot)| {
            let fox = company.profile(bot);
            let name = prompt::bot_name(company, bot);
            probed(
                format!("ds-waiting-{ix}"),
                div()
                    .flex_none()
                    .w(px(VERSION_W))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(fox_badge(&name, fox.and_then(|fox| fox.portrait.as_ref()), 16.0))
                            .child(div().text_size(px(12.5)).text_color(hex(MUTED)).child(t!("ds.waiting", bot = name).to_string())),
                    )
                    .child(skeleton(false)),
            )
        }));
        // A pick whose version changed since: said, with Use to pick it again as it is now.
        let changed = view.stale.get(&page.id).and_then(|id| page.version(id)).map(|version| {
            probed("ds-pick-changed", div().px(px(24.0)).pt(px(18.0)).text_size(px(13.5)).text_color(hex(ORANGE)).child(t!("ds.picked_changed", version = version.label.clone()).to_string()))
        });
        area.children(note).children(changed).child(div().flex().items_start().gap(px(16.0)).p(px(24.0)).children(columns)).into_any_element()
    }

    /// Under a ready version: Use A; once picked, the task building it (a link to it, with its
    /// status), or Make the task when it couldn't be made.
    fn use_row(&self, company: &CompanyView, view: &DesignView, page: &str, version: &Version, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        if version.state != VersionState::Ready || view.records.is_err() {
            return None;
        }
        let (page_id, version_id) = (page.to_string(), version.id.clone());
        let open = cx.listener(move |this, _, _, cx| this.ds_use_open(&page_id, &version_id, cx));
        if view.picked.get(page) != Some(&version.id) {
            let label = t!("ds.use", version = version.label.clone()).to_string();
            return Some(div().flex().child(probed(format!("ds-use-{ix}"), Button::new(("ds-use", ix), label).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(open))).into_any_element());
        }
        let Some((link, done)) = view.tasks.get(page) else {
            return Some(div().flex().child(probed(format!("ds-make-task-{ix}"), Button::new(("ds-make-task", ix), t!("ds.make_task").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(open))).into_any_element());
        };
        let name = link.id.clone().unwrap_or_else(|| format!("#{}", link.key));
        let status = company
            .projects
            .iter()
            .position(|project| project.id == link.project)
            .and_then(|at| company.task_rows().chain(company.cancelled_rows.iter()).find(|row| row.project == at && row.task.as_ref().is_some_and(|task| task.key == link.key)))
            .and_then(|row| row.task.as_ref())
            .map(|task| crate::shell::pages::tasks_page::status_title(task.status));
        let text = match (done, status) {
            (true, _) => t!("ds.built_in", task = name).to_string(),
            (false, Some(status)) => t!("ds.building_in", task = name, status = status).to_string(),
            (false, None) => t!("ds.building_in_bare", task = name).to_string(),
        };
        // In a Design tab it is only a line: the task's page is in Companies mode, and modes
        // change only from the top bar.
        if self.mode == crate::shell::CODE_MODE {
            return Some(div().flex().child(probed(format!("ds-task-{ix}"), div().text_size(px(13.0)).text_color(hex(MUTED)).child(text))).into_any_element());
        }
        let link = link.clone();
        Some(div().flex().child(probed(
            format!("ds-task-{ix}"),
            div()
                .id(("ds-task", ix))
                .text_size(px(13.0))
                .text_color(hex(BLUE))
                .cursor_pointer()
                .hover(|style| style.underline())
                .child(text)
                .on_click(cx.listener(move |this, _, window, cx| this.ds_open_task(&link, window, cx))),
        )).into_any_element())
    }

    /// A version as a sheet: being drawn (a skeleton), stopped without saving, failed with why,
    /// or an outline of its layers.
    fn version_sheet(&self, version: &Version, picked: bool, stalled: bool) -> AnyElement {
        let sheet = div()
            .w_full()
            .min_h(px(220.0))
            .rounded(px(8.0))
            .border_2()
            .border_color(if picked { hex(ORANGE) } else { hex(FIELD) })
            .bg(hex(PAPER))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(8.0));
        let note = |text: String| div().text_size(px(13.0)).line_height(px(19.0)).text_color(hex(INK_SOFT)).child(text);
        match version.state {
            VersionState::Drawing if stalled => return sheet.child(note(t!("ds.stopped_unsaved").into())).into_any_element(),
            VersionState::Drawing => return skeleton(true).into_any_element(),
            VersionState::Failed => {
                let why = version.note.clone().map(|why| t!("ds.failed_why", why = why).to_string()).unwrap_or_else(|| t!("ds.failed").into());
                return sheet.child(note(why)).into_any_element();
            },
            VersionState::Ready => {},
        }
        let layers = self.outline(version);
        let rows: Vec<AnyElement> = layers.iter().filter_map(outline_row).take(OUTLINE_ROWS).collect();
        if rows.is_empty() {
            return sheet.child(note(t!("ds.nothing_to_show").into())).into_any_element();
        }
        sheet.children(rows).into_any_element()
    }

    /// `version`'s layers, read once and again only when its document changes.
    fn outline(&self, version: &Version) -> Rc<Vec<Layer>> {
        let path = version.html_path();
        let stamp = std::fs::metadata(&path).and_then(|meta| meta.modified()).ok();
        if let Some((seen, layers)) = self.ds.outlines.borrow().get(&path)
            && *seen == stamp
        {
            return layers.clone();
        }
        let layers = Rc::new(design::layers(version));
        self.ds.outlines.borrow_mut().insert(path, (stamp, layers.clone()));
        layers
    }
}

/// A page's row line: who is drawing it, waiting for your OK, stopped short, or its versions.
pub(in crate::shell) fn page_line(company: &CompanyView, view: &DesignView, page: &design::Page) -> String {
    let now = loomfox_core::time::now_secs();
    let drawing = page.versions.iter().any(|version| version.state == VersionState::Drawing && !stalled(view, &page.id, version, now));
    let latest = view.asks.iter().rev().find(|(ask, _)| ask.pages.iter().any(|asked| asked.page == page.id));
    match latest {
        Some((ask, State::Drawing { .. } | State::Sending)) => t!("ds.bot_drawing", bot = prompt::bot_name(company, &ask.bot)).into(),
        Some((_, State::Held)) => t!("ds.waiting_for_ok").into(),
        Some((_, State::Stopped { .. } | State::NotStarted(_))) => t!("ds.stopped_short").into(),
        _ if drawing => t!("ds.drawing_now").into(),
        _ if page.versions.is_empty() => t!("ds.no_versions").into(),
        _ => crate::i18n::count(page.versions.len(), "ds.versions"),
    }
}

/// Whether `version` on `page` was left drawing: no ask going is drawing it, and an ask that
/// ended (stopped, or done counting others) left it, or it has sat untouched for a while. Its bot won't finish it.
fn stalled(view: &DesignView, page: &str, version: &Version, now: u64) -> bool {
    if version.state != VersionState::Drawing {
        return false;
    }
    let of = |live: bool| {
        view.asks
            .iter()
            .filter(move |(_, state)| state.live() == live)
            .any(|(ask, _)| asking::new_versions(&view.design, ask, page).iter().any(|each| each.id == version.id))
    };
    if of(true) {
        return false;
    }
    of(false) || loomfox_core::time::parse_rfc3339(&version.created).is_some_and(|at| now.saturating_sub(at) > asking::QUIET_SECS)
}

/// Designs ›, back to the library.
fn back_link(cx: &mut Context<Shell>) -> AnyElement {
    probed(
        "ds-back",
        div()
            .id("ds-back")
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(13.0))
            .text_color(hex(MUTED))
            .cursor_pointer()
            .hover(|style| style.text_color(hex(FG)))
            .child(t!("ds.title").to_string())
            .child(icon(CHEVRON_RIGHT).size(px(12.0)).text_color(hex(DIM)))
            .on_click(cx.listener(|this, _, _, cx| this.go(Page::Designs, cx))),
    )
}

/// A version still to come, as the drawing board shows it: grey bars in a dashed frame, with an
/// orange bar under them while it is being drawn.
fn skeleton(drawing: bool) -> Div {
    let bar = |width: f32, height: f32| div().w(relative(width)).h(px(height)).rounded(px(4.0)).bg(hex(SKELETON));
    div()
        .w_full()
        .min_h(px(220.0))
        .rounded(px(8.0))
        .border_1()
        .border_dashed()
        .border_color(hex(DASH))
        .bg(hex(CARD))
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(bar(0.6, 14.0))
        .child(bar(0.85, 8.0))
        .child(bar(0.7, 8.0))
        .child(div().w_full().h(px(80.0)).rounded(px(6.0)).bg(hex(SKELETON)))
        .child(bar(1.0, 20.0))
        .child(
            div()
                .mt(px(6.0))
                .w_full()
                .h(px(3.0))
                .rounded_full()
                .bg(hex(SKELETON))
                .when(drawing, |this| this.child(div().w(relative(0.6)).h_full().rounded_full().bg(hex(ORANGE)))),
        )
}

/// A layer as one line of a version's outline: a heading bold, a field as an empty box, a
/// button green, a picture grey; None for a layer with nothing to show.
fn outline_row(layer: &Layer) -> Option<AnyElement> {
    let text = layer.text.clone();
    let row = match layer.tag.as_str() {
        "h1" | "h2" => div().text_size(px(16.0)).line_height(px(20.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(INK)).child(text),
        "h3" | "h4" | "h5" | "h6" | "label" | "legend" => {
            if text.is_empty() {
                return None;
            }
            div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(INK)).child(text)
        },
        "input" | "textarea" | "select" => div()
            .h(px(26.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .rounded(px(5.0))
            .border_1()
            .border_color(hex(PAPER_LINE))
            .bg(gpui::white())
            .text_size(px(11.5))
            .text_color(hex(INK_SOFT))
            .child(text),
        "button" => div()
            .h(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .bg(hex(GREEN))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(gpui::white())
            .child(text),
        "img" | "svg" | "picture" | "video" => div().h(px(56.0)).rounded(px(6.0)).bg(hex(PAPER_LINE)),
        "a" if !text.is_empty() => div().text_size(px(12.5)).text_color(hex(GREEN)).child(text),
        _ if !text.is_empty() => div().text_size(px(12.5)).line_height(px(17.0)).text_color(hex(INK_SOFT)).child(text),
        _ => return None,
    };
    Some(row.into_any_element())
}

/// A card's picture: a sheet per version (three at most) on the boards' dotted dark, plain
/// cream sheets with a few lines, not the versions themselves.
fn thumbnail(versions: usize) -> AnyElement {
    let sheet = || {
        div()
            .flex_1()
            .min_w_0()
            .max_w(px(110.0))
            .h(px(112.0))
            .rounded(px(4.0))
            .bg(hex(PAPER))
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(div().w(relative(0.55)).h(px(6.0)).rounded(px(2.0)).bg(hex(INK)))
            .child(div().w(relative(0.75)).h(px(4.0)).rounded(px(2.0)).bg(hex(PAPER_LINE)))
            .child(div().w_full().h(px(12.0)).rounded(px(2.0)).border_1().border_color(hex(PAPER_LINE)))
            .child(div().w_full().h(px(12.0)).rounded(px(2.0)).border_1().border_color(hex(PAPER_LINE)))
            .child(div().mt_auto().w_full().h(px(12.0)).rounded(px(2.0)).bg(hex(GREEN)))
    };
    div()
        .h(px(150.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(16.0))
        .bg(hex(FIELD))
        .overflow_hidden()
        .children((0..versions.clamp(1, 3)).map(|_| sheet()))
        .when(versions == 0, |this| this.opacity(0.35))
        .into_any_element()
}

/// The small sheet beside a page's name.
fn page_glyph() -> Div {
    div()
        .flex_none()
        .w(px(30.0))
        .h(px(36.0))
        .rounded(px(3.0))
        .bg(hex(PAPER))
        .p(px(4.0))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(div().w(px(14.0)).h(px(3.0)).bg(hex(INK)))
        .child(div().w_full().h(px(3.0)).bg(hex(PAPER_LINE)))
        .child(div().w_full().h(px(3.0)).bg(hex(PAPER_LINE)))
        .child(div().mt_auto().w_full().h(px(4.0)).bg(hex(GREEN)))
}

/// The boards' segmented switch: a dark track with the picked segment raised.
fn segments<T: Clone + 'static>(
    id: &'static str,
    items: Vec<(String, bool)>,
    values: Vec<T>,
    pick: fn(&mut Shell, T),
    cx: &mut Context<Shell>,
) -> AnyElement {
    let parts: Vec<AnyElement> = items
        .into_iter()
        .zip(values)
        .enumerate()
        .map(|(ix, ((label, on), value))| {
            probed(
                format!("{id}-{ix}"),
                div()
                    .id((id, ix))
                    .px(px(11.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hex(if on { FG } else { MUTED }))
                    .cursor_pointer()
                    .when(on, |this| this.bg(hex(SEG_ON)))
                    .when(!on, |this| this.hover(|style| style.text_color(hex(FG))))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        pick(this, value.clone());
                        cx.notify();
                    })),
            )
        })
        .collect();
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(9.0))
        .border_1()
        .border_color(hex(LINE))
        .bg(hex(SEG_TRACK))
        .children(parts)
        .into_any_element()
}

#[cfg(test)]
mod tests;
