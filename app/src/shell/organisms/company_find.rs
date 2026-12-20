//! Search inside a company (⌘K in Companies mode): its tasks, bots, messages, files and pages,
//! with filters, a preview of the selected result and, when nothing matches, Give someone a task.
//! The rail's company search (⌥⌘F, `company_search`) finds companies by name instead.

use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, HighlightStyle, KeyDownEvent, MouseDownEvent, SharedString,
    StyledText, Window, deferred, div, hsla, prelude::*, px, relative,
};
use loomfox_core::find::{self, Hit, Kind, Target};
use loomfox_core::task::TaskStatus;
use loomfox_core::task_state::{self, TaskState};

use crate::data::CompanyView;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::task_state::state_badge;
use crate::shell::organisms::home_work::{Flow, state_of_row};
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::task_page::TaskTab;
use crate::shell::templates::companies::Page;
use crate::shell::{CODE_MODE, COMPANIES_MODE, Shell};
use crate::tokens::brand;
use crate::tokens::icons::{SEARCH, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::TextInput;
use crate::ui::kbd::Kbd;

/// Which results the search shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum Filter {
    #[default]
    All,
    Tasks,
    Bots,
    Messages,
    Files,
    Pages,
}

impl Filter {
    pub const ALL: [Self; 6] = [Self::All, Self::Tasks, Self::Bots, Self::Messages, Self::Files, Self::Pages];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Tasks => "Tasks",
            Self::Bots => "Bots",
            Self::Messages => "Messages",
            Self::Files => "Files",
            Self::Pages => "Pages",
        }
    }

    fn kind(self) -> Option<Kind> {
        match self {
            Self::Tasks => Some(Kind::Task),
            Self::Bots => Some(Kind::Bot),
            Self::Messages => Some(Kind::Message),
            Self::Files => Some(Kind::File),
            Self::All | Self::Pages => None,
        }
    }

    /// The next filter (Tab), or the one before (⇧Tab), wrapping around.
    pub fn step(self, back: bool) -> Self {
        let at = Self::ALL.iter().position(|filter| *filter == self).unwrap_or(0);
        let n = Self::ALL.len();
        Self::ALL[if back { (at + n - 1) % n } else { (at + 1) % n }]
    }
}

/// The search's state.
pub(in crate::shell) struct CompanyFind {
    pub open: bool,
    pub filter: Filter,
    /// The selected row among those shown.
    pub highlight: usize,
    pub input: Entity<TextInput>,
    /// What `query` found, read off the UI thread.
    pub hits: Vec<Hit>,
    /// The query `hits` are for; while it differs from the field's text, a search is running.
    pub query: String,
    /// Counts searches, so one that finishes after a newer one started is dropped.
    pub generation: u64,
    /// Opened by Message a bot…: picking a bot opens your chat with them, not their page.
    pub to_message: bool,
}

impl CompanyFind {
    pub fn new(input: Entity<TextInput>) -> Self {
        Self {
            open: false,
            filter: Filter::All,
            highlight: 0,
            input,
            hits: Vec::new(),
            query: String::new(),
            generation: 0,
            to_message: false,
        }
    }
}

/// A page of the company to go to.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct PageHit {
    pub label: String,
    pub meta: String,
    pub page: Page,
}

/// One row of results.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum FindRow {
    Hit(Hit),
    Page(PageHit),
}

/// The company's pages: its own, then its channels (by name) and its projects (id, name).
pub(in crate::shell) fn pages(channels: &[String], projects: &[(String, String)]) -> Vec<PageHit> {
    let own = [
        ("Needs you", Page::Inbox),
        ("Home", Page::Home),
        ("Bots", Page::Workers),
        ("Org chart", Page::Org),
        ("Workflows", Page::Workflows),
        ("Spend", Page::Spend),
        ("Skills", Page::Skills),
        ("Connectors", Page::Connectors),
        ("Storefront", Page::Storefront),
        ("Notes", Page::Notes),
    ];
    let mut out: Vec<PageHit> =
        own.into_iter().map(|(label, page)| PageHit { label: label.into(), meta: "Page".into(), page }).collect();
    out.extend(channels.iter().map(|name| PageHit { label: format!("#{name}"), meta: "Channel".into(), page: Page::Channel(name.clone()) }));
    out.extend(
        projects.iter().map(|(id, name)| PageHit { label: name.clone(), meta: "Project".into(), page: Page::Project(id.clone()) }),
    );
    out
}

/// A hit's first line as plain words: a message's first line may be a bot's `# Heading`.
fn hit_title(hit: &Hit) -> String {
    match hit.kind {
        Kind::Message => crate::shell::organisms::markdown::plain_first(&hit.title),
        _ => hit.title.clone(),
    }
}

/// What the search shows for `filter`: the hits (grouped, as [`find::find`] orders them) and the
/// pages whose name contains `query` (every page for an empty query), pages last.
pub(in crate::shell) fn rows(hits: &[Hit], pages: &[PageHit], query: &str, filter: Filter) -> Vec<FindRow> {
    let query = query.trim().to_lowercase();
    let pages = pages.iter().filter(|page| page.label.to_lowercase().contains(&query)).cloned().map(FindRow::Page);
    let hits = hits.iter().filter(|hit| filter.kind().is_none_or(|kind| hit.kind == kind)).cloned().map(FindRow::Hit);
    match filter {
        Filter::All => hits.chain(pages).collect(),
        Filter::Pages => pages.collect(),
        _ => hits.collect(),
    }
}

/// How many rows each filter would show.
pub(in crate::shell) fn counts(hits: &[Hit], pages: &[PageHit], query: &str) -> Vec<(Filter, usize)> {
    Filter::ALL.iter().map(|&filter| (filter, rows(hits, pages, query, filter).len())).collect()
}

/// A task as its row shows it: where it stands (its live session's state, else its status's
/// and what holds it up) and its group, the same on every screen.
fn task_marks(company: &CompanyView, project: &str, key: &str, status: TaskStatus, fox: bool) -> (Flow, TaskState) {
    let now = loomfox_core::time::now_secs();
    let row = company
        .task_rows()
        .filter(|row| company.projects.get(row.project).is_some_and(|p| p.id == project))
        .find(|row| row.task.as_ref().is_some_and(|task| task.key == key));
    let state = row.and_then(|row| state_of_row(company, row, now)).unwrap_or_else(|| task_state::derive(status, &[], 0, now));
    (Flow::of(&state, status, fox, now), state)
}

/// A bot's live state: a session asking you something first, else one running.
fn bot_state(company: &CompanyView, id: &str) -> Option<TaskState> {
    let runs: Vec<_> = company.home.runs.iter().filter(|run| run.fox.as_deref() == Some(id)).collect();
    runs.iter().find(|run| run.needs_you).or_else(|| runs.first()).map(|run| run.state.clone())
}

fn group_label(row: &FindRow) -> &'static str {
    match row {
        FindRow::Hit(hit) => match hit.kind {
            Kind::Task => "Tasks",
            Kind::Bot => "Bots",
            Kind::Message => "Messages",
            Kind::File => "Files",
        },
        FindRow::Page(_) => "Pages",
    }
}

/// `text` with the places of `query` in the brand colour.
fn marked(text: String, query: &str) -> StyledText {
    let style = HighlightStyle { color: Some(brand::fox_orange()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
    let highlights: Vec<_> = find::ranges(&text, query).into_iter().map(|range| (range, style)).collect();
    StyledText::new(SharedString::from(text)).with_highlights(highlights)
}

impl Shell {
    /// Whether ⌘K searches the company (Companies mode, a company shown) rather than the open project.
    pub(in crate::shell) fn company_find_applies(&self) -> bool {
        self.mode == COMPANIES_MODE
            && !self.companies.is_empty()
            && self.new_co.is_none()
            && self.new_globe.is_none()
            && !self.agent_settings.open
    }

    /// Opens the search with an empty, focused field and every result shown.
    pub(in crate::shell) fn open_company_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.current_company().map(|company| company.name.clone()) else { return };
        self.company_search.open = false;
        self.globe_menu.open = false;
        let find = &mut self.company_find;
        find.open = true;
        find.filter = Filter::All;
        find.to_message = false;
        find.highlight = 0;
        find.input.update(cx, |input, cx| {
            input.set_placeholder(format!("Search {name}"), cx);
            input.set_text("", window, cx);
        });
        let handle = self.company_find.input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn close_company_find(&mut self, cx: &mut Context<Self>) {
        self.company_find.open = false;
        self.refocus = true;
        cx.notify();
    }

    /// The field changed: searches the company again, off the UI thread.
    pub(in crate::shell) fn company_find_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.company_find.input.read(cx).text().trim().to_string();
        self.company_find.highlight = 0;
        self.company_find.generation += 1;
        let generation = self.company_find.generation;
        let path = self.current_company().map(|company| company.path.clone());
        // With nothing typed, the Bots filter lists every bot; the others wait for a query.
        let every_bot = query.is_empty() && self.company_find.filter == Filter::Bots;
        let (Some(path), false) = (path, query.is_empty() && !every_bot) else {
            self.company_find.hits.clear();
            self.company_find.query = query;
            cx.notify();
            return;
        };
        let task = cx.background_executor().spawn({
            let query = query.clone();
            async move {
                loomfox_core::Company::open(&path)
                    .map(|company| if every_bot { find::bots(&company) } else { find::find(&company, &query) })
                    .unwrap_or_default()
            }
        });
        cx.spawn(async move |this, cx| {
            let hits = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.company_find.generation == generation {
                    this.company_find.hits = hits;
                    this.company_find.query = query;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn company_find_text(&self, cx: &gpui::App) -> String {
        self.company_find.input.read(cx).text().trim().to_string()
    }

    fn company_pages(&self) -> Vec<PageHit> {
        let Some(company) = self.current_company() else { return Vec::new() };
        let channels: Vec<String> = company.channels.iter().map(|channel| channel.name.clone()).collect();
        let projects: Vec<(String, String)> =
            company.projects.iter().filter(|project| !project.hidden).map(|project| (project.id.clone(), project.name.clone())).collect();
        pages(&channels, &projects)
    }

    /// The rows shown now. The hits wait for the search of what is typed; pages match at once.
    pub(in crate::shell) fn company_find_rows(&self, cx: &gpui::App) -> Vec<FindRow> {
        let text = self.company_find_text(cx);
        let hits: &[Hit] = if self.company_find.query == text { &self.company_find.hits } else { &[] };
        rows(hits, &self.company_pages(), &text, self.company_find.filter)
    }

    /// What the probe prints: closed, or filter, row, query and how many rows.
    #[cfg(feature = "screenshot")]
    pub(in crate::shell) fn company_find_state(&self, cx: &gpui::App) -> String {
        if !self.company_find.open {
            return "closed".into();
        }
        let rows = self.company_find_rows(cx);
        format!("{:?}:{}:{:?}:{}", self.company_find.filter, self.company_find.highlight, self.company_find_text(cx), rows.len())
    }

    /// Message a bot…: the search, listing the company's bots; picking one opens your chat.
    #[cfg(any(target_os = "macos", test, feature = "screenshot"))]
    pub(in crate::shell) fn open_message_bot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_company_find(window, cx);
        let Some(name) = self.current_company().map(|company| company.name.clone()) else { return };
        self.company_find.to_message = true;
        self.company_find.input.update(cx, |input, cx| input.set_placeholder(format!("Message a bot in {name}"), cx));
        self.set_find_filter(Filter::Bots, cx);
    }

    pub(in crate::shell) fn set_find_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        let was = self.company_find.filter;
        self.company_find.filter = filter;
        self.company_find.highlight = 0;
        // Bots lists every bot before anything is typed: fetch them, or let them go.
        if self.company_find_text(cx).is_empty() && (filter == Filter::Bots) != (was == Filter::Bots) {
            self.company_find_changed(cx);
        }
        cx.notify();
    }

    fn company_find_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.company_find_rows(cx);
        let count = rows.len().max(1);
        let highlight = self.company_find.highlight.min(count - 1);
        let modifiers = &event.keystroke.modifiers;
        match event.keystroke.key.as_str() {
            "down" => self.company_find.highlight = (highlight + 1) % count,
            "up" => self.company_find.highlight = (highlight + count - 1) % count,
            "tab" => self.set_find_filter(self.company_find.filter.step(modifiers.shift), cx),
            "enter" => match rows.get(highlight).cloned() {
                Some(row) if modifiers.platform => self.find_in_code(&row, window, cx),
                Some(row) => self.find_open(&row, window, cx),
                None => self.find_give_task(window, cx),
            },
            "escape" => self.close_company_find(cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Opens a row's page: a task's, a bot's, a channel's, or the page itself.
    fn find_open(&mut self, row: &FindRow, window: &mut Window, cx: &mut Context<Self>) {
        if self.company_find.to_message && matches!(row, FindRow::Hit(hit) if matches!(hit.target, Target::Bot(_))) {
            return self.find_reply(row, window, cx);
        }
        self.close_company_find(cx);
        match row {
            FindRow::Hit(hit) => match &hit.target {
                Target::Task { project, key } | Target::File { project, key, .. } => self.open_task_page(project, key, window, cx),
                Target::Bot(id) => self.go(Page::Worker(id.clone()), cx),
                Target::Post { channel, .. } => self.open_channel(channel, cx),
            },
            FindRow::Page(page) => match &page.page {
                Page::Channel(name) => self.open_channel(name, cx),
                Page::Project(id) => self.open_project_page(id, cx),
                Page::Notes => self.open_notes(cx),
                other => self.go(other.clone(), cx),
            },
        }
    }

    /// Reply: a task's chat with its reply box focused, a channel, or a bot's conversation.
    fn find_reply(&mut self, row: &FindRow, window: &mut Window, cx: &mut Context<Self>) {
        let FindRow::Hit(hit) = row else { return };
        match &hit.target {
            Target::Task { project, key } | Target::File { project, key, .. } => {
                self.close_company_find(cx);
                self.open_task_page(project, key, window, cx);
                self.tp.tab = TaskTab::Chat;
                self.refocus = false;
                let handle = self.tp.reply.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            },
            Target::Post { channel, .. } => {
                let channel = channel.clone();
                self.close_company_find(cx);
                self.open_channel(&channel, cx);
            },
            Target::Bot(id) => {
                let id = id.clone();
                self.close_company_find(cx);
                self.open_direct(id, cx);
            },
        }
    }

    /// A task's folder in Code, once it has been made.
    fn task_folder(&self, project: &str, key: &str) -> Option<std::path::PathBuf> {
        let company = self.current_company()?;
        company
            .rows
            .iter()
            .find(|row| {
                company.projects.get(row.project).is_some_and(|p| p.id == project)
                    && row.task.as_ref().is_some_and(|task| task.key == key)
            })
            .filter(|row| row.exists)
            .map(|row| row.path.clone())
    }

    /// Where Open in Code goes, if anywhere: a file, or a task's folder.
    fn code_target(&self, row: &FindRow) -> Option<std::path::PathBuf> {
        let FindRow::Hit(hit) = row else { return None };
        match &hit.target {
            // A file opens as a tab of the selected folder, so it needs one.
            Target::File { path, .. } => self.selected.as_ref().map(|_| path.clone()),
            Target::Task { project, key } => self.task_folder(project, key),
            _ => None,
        }
    }

    /// Open in Code: the file in a tab, or the task's folder selected.
    fn find_in_code(&mut self, row: &FindRow, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.code_target(row) else { return };
        self.close_company_find(cx);
        self.mode = CODE_MODE;
        if matches!(row, FindRow::Hit(Hit { target: Target::File { .. }, .. })) {
            self.open_file(path, window, cx);
        } else {
            self.select_worktree(Some(path), window, cx);
        }
    }

    /// Give someone a task: Home's composer with what was typed in it.
    fn find_give_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.company_find_text(cx);
        self.close_company_find(cx);
        self.go(Page::Home, cx);
        // An unsent draft stays; what was typed goes after it.
        self.home.text.update(cx, |input, cx| {
            let draft = input.text().trim_end().to_string();
            let text = if draft.is_empty() { text } else { format!("{draft}\n{text}") };
            input.prefill(text, cx)
        });
        self.refocus = false;
        let handle = self.home.text.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// The search over the window, when open.
    pub(in crate::shell) fn company_find_overlay(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.company_find.open || !self.company_find_applies() {
            return None;
        }
        let company = self.current_company()?;
        let text = self.company_find_text(cx);
        let searching = !text.is_empty() && self.company_find.query != text;
        let hits: &[Hit] = if searching { &[] } else { &self.company_find.hits };
        let pages = self.company_pages();
        let rows = rows(hits, &pages, &text, self.company_find.filter);
        let highlight = self.company_find.highlight.min(rows.len().saturating_sub(1));
        let header = div()
            .h(px(52.0))
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .child(icon(SEARCH).size(px(16.0)).text_color(theme.muted_foreground))
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(brand::fox_orange().opacity(0.14))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(brand::fox_orange())
                    .child(company.name.clone()),
            )
            .child(div().flex_1().min_w_0().text_base().child(self.company_find.input.clone()))
            .child(Kbd::new("esc"));
        let tabs: Vec<AnyElement> = counts(hits, &pages, &text)
            .into_iter()
            .map(|(filter, count)| {
                let on = filter == self.company_find.filter;
                let tab = div()
                    .id(SharedString::from(format!("co-search-filter-{}", filter.label())))
                    .px_3()
                    .py(px(6.0))
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_sm()
                    .when(on, |this| this.bg(theme.accent).font_weight(FontWeight::SEMIBOLD))
                    .when(!on, |this| this.text_color(theme.muted_foreground))
                    .hover(|style| style.bg(theme.accent))
                    .child(filter.label())
                    .when(!text.is_empty() || filter == Filter::Pages, |this| {
                        this.child(div().text_xs().text_color(theme.muted_foreground).child(count.to_string()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_find_filter(filter, cx)));
                probed(format!("co-search-filter-{}", filter.label().to_lowercase()), tab)
            })
            .collect();
        let filters = div().px_3().py_2().flex().gap_1().border_b_1().border_color(theme.border).children(tabs);
        let body = if rows.is_empty() && searching {
            div().flex_1().p_6().text_sm().text_color(theme.muted_foreground).child("Searching…").into_any_element()
        } else if rows.is_empty() {
            self.find_empty(company, &text, theme, cx)
        } else {
            let mut list: Vec<AnyElement> = Vec::new();
            let mut group = "";
            for (ix, row) in rows.iter().enumerate() {
                let label = group_label(row);
                // Kinds are grouped; a line between groups, not a caption over each.
                if label != group {
                    if !group.is_empty() {
                        list.push(div().mx_3().my_1().h(px(1.0)).bg(theme.border).into_any_element());
                    }
                    group = label;
                }
                list.push(self.find_result_row(company, ix, row, ix == highlight, &text, theme, cx));
            }
            if !text.is_empty() {
                let give = div()
                    .id("co-search-give-row")
                    .mx_2()
                    .mt_2()
                    .mb_2()
                    .px_3()
                    .py_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.accent))
                    .text_sm()
                    .child(format!("Give someone a task: “{text}”"))
                    .on_click(cx.listener(|this, _, window, cx| this.find_give_task(window, cx)));
                list.push(probed("co-search-give-row", give));
            }
            let preview = rows.get(highlight).map(|row| self.find_preview(company, row, theme, cx));
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .id("co-search-list")
                        .flex_1()
                        .min_w_0()
                        .overflow_y_scroll()
                        .py_1()
                        .child(div().flex().flex_col().children(list)),
                )
                .when_some(preview, |this, preview| this.child(preview))
                .into_any_element()
        };
        let hint = |keys: &str, what: &str| {
            div().flex().items_center().gap_1().child(Kbd::new(keys.to_string())).child(what.to_string())
        };
        let footer = div()
            .h(px(36.0))
            .px_4()
            .flex()
            .items_center()
            .gap_4()
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(hint("↑↓", "move"))
            .child(hint("↵", "open"))
            .child(hint("⌘↵", "open in Code"))
            .child(hint("tab", "filter"))
            .child(div().flex_1())
            .child(format!("Only {} is searched", company.name));
        let panel = div()
            .id("co-search")
            .occlude()
            .w(px(880.0))
            .max_w(relative(0.94))
            .h(px(540.0))
            .max_h(relative(0.86))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .shadow_lg()
            .child(header)
            .child(filters)
            .child(body)
            .child(footer);
        let overlay = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(hsla(0.0, 0.0, 0.0, 0.45))
            .flex()
            .justify_center()
            .pt(px(72.0))
            .child(
                div()
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_company_find(cx)))
                    .capture_key_down(cx.listener(Self::company_find_key))
                    .child(probed("co-search", panel)),
            );
        Some(deferred(overlay).with_priority(4).into_any_element())
    }

    #[allow(clippy::too_many_arguments)]
    fn find_result_row(
        &self,
        company: &CompanyView,
        ix: usize,
        row: &FindRow,
        lit: bool,
        query: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, meta, mark) = match row {
            FindRow::Hit(hit) => {
                let mut meta = hit.meta.join(" · ");
                if let Some(snippet) = &hit.snippet {
                    let snippet = crate::shell::organisms::markdown::plain_line(snippet);
                    meta = if meta.is_empty() { snippet } else { format!("{meta} · {snippet}") };
                }
                // A task says its row's badge; a bot, its session's shape and word.
                let mark = match (&hit.kind, &hit.target, hit.status) {
                    (Kind::Task, Target::Task { project, key }, Some(status)) => {
                        let (_, state) = task_marks(company, project, key, status, hit.fox.is_some());
                        Some(state_badge(&state, format!("co-search-{ix}"), theme, cx))
                    },
                    (Kind::Bot, Target::Bot(id), _) => bot_state(company, id).map(|state| {
                        let glyph = Glyph::of(&state);
                        crate::shell::molecules::task_state::glyph_badge(glyph, state.badge_word(), format!("co-search-{ix}"), theme, cx)
                    }),
                    _ => None,
                };
                (hit_title(hit), meta, mark)
            },
            FindRow::Page(page) => (page.label.clone(), page.meta.clone(), None),
        };
        let row_el = div()
            .id(("co-search-row", ix))
            .mx_2()
            .px_3()
            .py(px(6.0))
            .flex()
            .items_center()
            .gap_3()
            .rounded(px(6.0))
            .cursor_pointer()
            .when(lit, |this| this.bg(theme.accent))
            .hover(|style| style.bg(theme.accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(marked(title, query)))
                    .when(!meta.is_empty(), |this| {
                        this.child(div().truncate().text_xs().text_color(theme.muted_foreground).child(marked(meta, query)))
                    }),
            )
            .children(mark)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.company_find.highlight = ix;
                cx.notify();
            }));
        let row = row.clone();
        let row_el = row_el.on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            if event.click_count >= 2 {
                this.find_open(&row, window, cx);
            }
        }));
        probed(format!("co-search-row-{ix}"), row_el)
    }

    fn find_preview(&self, company: &CompanyView, row: &FindRow, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let field = |name: &str, value: String| {
            div()
                .flex()
                .gap_2()
                .text_xs()
                .child(div().w(px(64.0)).flex_none().text_color(theme.muted_foreground).child(name.to_string()))
                .child(div().flex_1().min_w_0().truncate().child(value))
        };
        let mut pane = div()
            .id("co-search-preview")
            .w(px(300.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .border_l_1()
            .border_color(theme.border)
            .bg(brand::panel());
        let button = |name: &'static str, label: &'static str, primary: bool| {
            Button::new(name, label)
                .variant(if primary { ButtonVariant::Default } else { ButtonVariant::Outline })
                .size(ButtonSize::Sm)
        };
        let mut actions: Vec<AnyElement> = Vec::new();
        match row {
            FindRow::Hit(hit) => {
                pane = pane
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).whitespace_normal().child(hit_title(hit)));
                // The badge, then the line under it: the state's shape and words in its colour.
                let state = match (&hit.target, hit.status) {
                    (Target::Task { project, key }, Some(status)) => {
                        let (_, state) = task_marks(company, project, key, status, hit.fox.is_some());
                        pane = pane.child(div().flex().child(state_badge(&state, "co-search-preview", theme, cx)));
                        Some(state)
                    },
                    (Target::Bot(id), _) => bot_state(company, id),
                    _ => None,
                };
                if let Some(state) = state {
                    let glyph = Glyph::of(&state);
                    let line = crate::shell::molecules::task_state::state_line(&state, None, "co-search-preview", now, theme, cx);
                    pane = pane.child(probed(format!("co-search-preview-state-{}", glyph.name()), line));
                }
                if !hit.meta.is_empty() {
                    pane = pane.child(field("Where", hit.meta.join(" · ")));
                }
                if let Some(fox) = hit.fox.as_deref().and_then(|id| company.profile(id)) {
                    pane = pane.child(field("Bot", fox.name.clone()));
                }
                if let Some(branch) = &hit.branch {
                    pane = pane.child(field("Branch", branch.clone()));
                }
                if let Some(at) = loomfox_core::time::parse_rfc3339(&hit.at) {
                    pane = pane.child(field("Updated", loomfox_core::time::ago(at, now)));
                }
                if !hit.body.is_empty() {
                    // A message or report as task chat shows it: Markdown, not its syntax.
                    let key = "co-find-body";
                    let words = self.chat_text(key, &hit.body, Some(company), theme, cx);
                    pane = pane.child(
                        div()
                            .min_w_0()
                            .p_3()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .whitespace_normal()
                            .text_color(theme.muted_foreground)
                            .child(words),
                    );
                }
                let open_label = match hit.target {
                    Target::Task { .. } => "Open task",
                    Target::File { .. } => "Open task",
                    Target::Bot(_) => "Open bot",
                    Target::Post { .. } => "Open channel",
                };
                let open = row.clone();
                actions.push(probed(
                    "co-search-open",
                    button("co-search-open", open_label, true)
                        .on_click(cx.listener(move |this, _, window, cx| this.find_open(&open, window, cx))),
                ));
                let reply = row.clone();
                let reply_label = if matches!(hit.target, Target::Bot(_)) { "Message" } else { "Reply" };
                actions.push(probed(
                    "co-search-reply",
                    button("co-search-reply", reply_label, false)
                        .on_click(cx.listener(move |this, _, window, cx| this.find_reply(&reply, window, cx))),
                ));
                if matches!(hit.target, Target::Task { .. } | Target::File { .. }) {
                    let code = row.clone();
                    actions.push(probed(
                        "co-search-code",
                        button("co-search-code", "Open in Code", false)
                            .disabled(self.code_target(row).is_none())
                            .on_click(cx.listener(move |this, _, window, cx| this.find_in_code(&code, window, cx))),
                    ));
                }
            },
            FindRow::Page(page) => {
                pane = pane
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(page.label.clone()))
                    .when(!page.meta.is_empty(), |this| {
                        this.child(div().text_sm().text_color(theme.muted_foreground).child(page.meta.clone()))
                    });
                let open = row.clone();
                actions.push(probed(
                    "co-search-open",
                    button("co-search-open", "Go to page", true)
                        .on_click(cx.listener(move |this, _, window, cx| this.find_open(&open, window, cx))),
                ));
            },
        }
        pane.child(div().flex().flex_wrap().gap_2().children(actions)).into_any_element()
    }

    /// Nothing matches: Give someone a task with what was typed, who would get it, and pages to go to.
    fn find_empty(&self, company: &CompanyView, query: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let worker = self.composer_worker(company).map(|fox| fox.name.clone());
        let project = company
            .code_projects()
            .find(|(_, project)| !project.hidden)
            .map(|(_, project)| project.name.clone())
            .or_else(|| company.projects.iter().find(|project| !project.hidden).map(|project| project.name.clone()));
        let suggestion = match (worker, project) {
            (Some(worker), Some(project)) => Some(format!("Goes to {worker}, in {project}. You can change both on Home.")),
            (Some(worker), None) => Some(format!("Goes to {worker}. Add a project first: a task runs in a project.")),
            (None, _) => Some("Hire a bot first, then give them a task.".to_string()),
        };
        let give = Button::new("co-search-give", "Give someone a task")
            .on_click(cx.listener(|this, _, window, cx| this.find_give_task(window, cx)));
        let link = |name: &'static str, label: &'static str, page: Page| {
            div()
                .id(name)
                .text_sm()
                .text_color(brand::fox_orange())
                .cursor_pointer()
                .hover(|style| style.underline())
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_company_find(cx);
                    this.go(page.clone(), cx);
                }))
        };
        div()
            .flex_1()
            .p_6()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Nothing in {} matches “{query}”.", company.name)),
            )
            .child(div().text_sm().text_color(theme.muted_foreground).child(format!("Turn it into a task: “{query}”.")))
            .child(div().flex().child(probed("co-search-give", give)))
            .children(suggestion.map(|line| div().text_xs().text_color(theme.muted_foreground).child(line)))
            .child(
                div()
                    .pt_2()
                    .flex()
                    .gap_4()
                    .child(div().text_xs().text_color(theme.muted_foreground).child("Go to"))
                    .child(probed("co-search-go-inbox", link("co-search-go-inbox", "Needs you", Page::Inbox)))
                    .child(probed("co-search-go-home", link("co-search-go-home", "Home", Page::Home)))
                    .child(probed("co-search-go-bots", link("co-search-go-bots", "Bots", Page::Workers))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(kind: Kind, title: &str) -> Hit {
        Hit {
            kind,
            title: title.into(),
            meta: Vec::new(),
            snippet: None,
            body: String::new(),
            at: String::new(),
            status: None,
            fox: None,
            branch: None,
            target: Target::Bot(title.into()),
            rank: 0,
        }
    }

    fn titles(rows: &[FindRow]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                FindRow::Hit(hit) => hit.title.clone(),
                FindRow::Page(page) => page.label.clone(),
            })
            .collect()
    }

    #[test]
    fn a_task_result_shows_its_row_badge_and_state_as_every_screen_does() {
        use crate::data::{ProjectView, RunView, TaskRow, WorktreeRow};
        use loomfox_core::task_state::Badge;
        let mut company = CompanyView::default();
        company.projects.push(ProjectView {
            id: "site".into(),
            name: "Website".into(),
            path: "/home/me/site".into(),
            repo: None,
            external: None,
            hidden: false,
            icon: None,
            detached: None,
            hooks_off: false,
            editor: None,
            lead: None,
        });
        let task = |key: &str, status| TaskRow {
            key: key.into(),
            n: None,
            id: None,
            goal: None,
            parent: None,
            deps: Vec::new(),
            blocked: None,
            title: String::new(),
            body: String::new(),
            status,
            agent: None,
            base: None,
            branch: None,
            ahead: None,
            legacy: false,
            updated: String::new(),
            pr: None,
            merges_on_github: false,
            merged: None,
            archived: false,
            labels: Vec::new(),
        };
        for (key, status) in [("1", TaskStatus::Doing), ("2", TaskStatus::Review)] {
            company.rows.push(WorktreeRow {
                project: 0,
                kind: loomfox_core::WorktreeKind::Linked,
                fox: Some("ren".into()),
                label: String::new(),
                path: Default::default(),
                exists: true,
                task: Some(task(key, status)),
            });
        }
        let state = TaskState::Interrupted { since: 1 };
        company.home.runs.push(RunView {
            file: "/nowhere/s.jsonl".into(),
            worktree: None,
            fox: Some("ren".into()),
            project: "site".into(),
            task: None,
            task_key: Some("1".into()),
            agent: "claude".into(),
            started: 1,
            last: 1,
            needs_you: state.face(1).needs_you,
            state: state.clone(),
            reachable: false,
            detail: None,
            usd: 0.0,
            status: Some(TaskStatus::Doing),
            session: Default::default(),
            open_jobs: Vec::new(),
        });
        // Held: the badge says why ("interrupted", not "in progress"), the line its own words.
        let (flow, shown) = task_marks(&company, "site", "1", TaskStatus::Doing, true);
        assert_eq!((flow, &*flow.label()), (Flow::Held(Badge::Interrupted), "Interrupted"));
        assert_eq!((Glyph::of(&shown), shown), (Glyph::Interrupted, state));
        // In review is blue "in review", with the half circle.
        let (flow, shown) = task_marks(&company, "site", "2", TaskStatus::Review, true);
        assert_eq!((flow, &*flow.label(), Glyph::of(&shown)), (Flow::Review, "In review", Glyph::Review));
        assert_eq!(shown.badge_word(), "In review");
        let blue: gpui::Hsla = gpui::rgb(0x8AB4FF).into();
        assert_eq!(flow.color(), blue);
        // Marked waiting on you: orange Needs you, never "blocked". Waiting on an open task:
        // grey "Waiting on KTS-9"; once that task is done, nothing holds it.
        let mut row = |key: &str, id: &str, status, edit: &dyn Fn(&mut TaskRow)| {
            let mut task = task(key, status);
            task.id = Some(id.into());
            edit(&mut task);
            company.rows.push(WorktreeRow {
                project: 0,
                kind: loomfox_core::WorktreeKind::Linked,
                fox: Some("ren".into()),
                label: String::new(),
                path: Default::default(),
                exists: true,
                task: Some(task),
            });
        };
        row("3", "KTS-3", TaskStatus::Todo, &|task| {
            task.blocked = Some(loomfox_core::task::Blocked { by: "you".into(), reason: "the final logo".into() })
        });
        row("4", "KTS-4", TaskStatus::Todo, &|task| task.deps = vec!["KTS-9".into()]);
        row("9", "KTS-9", TaskStatus::Doing, &|_| {});
        let (flow, shown) = task_marks(&company, "site", "3", TaskStatus::Todo, true);
        assert_eq!((flow, shown.badge_word()), (Flow::Held(Badge::NeedsYou), "Needs you".to_string()));
        assert_eq!(shown.face(0).label, "Needs you: the final logo");
        assert_eq!(Glyph::of(&shown), Glyph::NeedsYou);
        let (flow, shown) = task_marks(&company, "site", "4", TaskStatus::Todo, true);
        assert_eq!((flow, shown.badge_word()), (Flow::Waiting, "Waiting on KTS-9".to_string()));
        assert_eq!((&*flow.label(), Glyph::of(&shown)), ("Waiting on", Glyph::WaitingOn));
        if let Some(task) = company.rows.iter_mut().filter_map(|row| row.task.as_mut()).find(|task| task.key == "9") {
            task.status = TaskStatus::Done;
        }
        let (flow, shown) = task_marks(&company, "site", "4", TaskStatus::Todo, true);
        assert_eq!((flow, shown), (Flow::Todo, TaskState::Queued));
    }

    #[test]
    fn filters_keep_their_kind_and_all_keeps_pages_last() {
        let hits = [hit(Kind::Task, "Fix spend chart"), hit(Kind::Bot, "Spencer"), hit(Kind::Message, "#launch · ren")];
        let pages = pages(&["spend-review".into()], &[("site".into(), "Website".into())]);
        assert_eq!(titles(&rows(&hits, &pages, "spe", Filter::All)), ["Fix spend chart", "Spencer", "#launch · ren", "Spend", "#spend-review"]);
        assert_eq!(titles(&rows(&hits, &pages, "spe", Filter::Tasks)), ["Fix spend chart"]);
        assert_eq!(titles(&rows(&hits, &pages, "spe", Filter::Bots)), ["Spencer"]);
        assert_eq!(titles(&rows(&hits, &pages, "spe", Filter::Pages)), ["Spend", "#spend-review"]);
        assert!(rows(&hits, &pages, "spe", Filter::Files).is_empty());
        let counts = counts(&hits, &pages, "spe");
        assert_eq!(counts[0], (Filter::All, 5));
        assert_eq!(counts[5], (Filter::Pages, 2));
    }

    #[test]
    fn an_empty_query_lists_every_page_and_project() {
        let pages = pages(&["launch".into()], &[("site".into(), "Website".into())]);
        let shown = rows(&[], &pages, "  ", Filter::All);
        assert_eq!(shown.len(), 12);
        assert_eq!(shown.last(), Some(&FindRow::Page(PageHit { label: "Website".into(), meta: "Project".into(), page: Page::Project("site".into()) })));
    }

    #[test]
    fn tab_steps_through_the_filters_and_wraps() {
        assert_eq!(Filter::All.step(false), Filter::Tasks);
        assert_eq!(Filter::Pages.step(false), Filter::All);
        assert_eq!(Filter::All.step(true), Filter::Pages);
    }
}
