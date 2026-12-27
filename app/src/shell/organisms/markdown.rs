//! Markdown tabs: a file rendered with GPUI elements (Preview) or edited as text (Source),
//! saved with ⌘S. Parsing is pulldown-cmark's; [`parse`] turns its events into a few block
//! kinds this view knows how to draw.

use loomfox_core::platform::RealPath;
use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AnyView, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontStyle, FontWeight, Hsla,
    InteractiveText, SharedString, StrikethroughStyle, StyledText, Subscription, TextRun, UnderlineStyle, WeakEntity,
    Window, actions, div, prelude::*, px,
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::tokens::brand;
use crate::tokens::theme::ActiveTheme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::textarea::Textarea;

actions!(markdown, [Save]);

/// A relative link to a file inside the company folder was clicked: open it in a tab.
pub struct OpenFile(pub PathBuf);

/// Where a link may go. Link text comes from repos and agents, so only web and mail links reach
/// the OS, and relative links only open files inside the company folder, in Loomfox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    External(String),
    File(PathBuf),
    Refused,
}

const ALLOWED_SCHEMES: &[&str] = &["http", "https", "mailto"];

/// What clicking `dest` in a file in `dir` does. `root` is the company folder; relative links
/// that resolve outside it (or to nothing) are refused, as is every scheme but http(s) and mailto.
pub fn classify_link(dest: &str, dir: &Path, root: Option<&Path>) -> LinkTarget {
    let dest = dest.trim();
    match url::Url::parse(dest) {
        Ok(url) => {
            if ALLOWED_SCHEMES.contains(&url.scheme().to_ascii_lowercase().as_str()) {
                LinkTarget::External(url.to_string())
            } else {
                LinkTarget::Refused
            }
        },
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            let (Some(root), Ok(base)) = (root, url::Url::from_directory_path(dir)) else { return LinkTarget::Refused };
            let Ok(mut joined) = base.join(dest) else { return LinkTarget::Refused };
            joined.set_fragment(None);
            joined.set_query(None);
            if joined.scheme() != "file" {
                return LinkTarget::Refused;
            }
            let Ok(path) = joined.to_file_path() else { return LinkTarget::Refused };
            // Canonical paths, so `..` and symlinks can't step outside the company folder.
            match (path.real_path(), root.real_path()) {
                (Ok(path), Ok(root)) if path.starts_with(&root) && path.is_file() => LinkTarget::File(path),
                _ => LinkTarget::Refused,
            }
        },
        Err(_) => LinkTarget::Refused,
    }
}

/// The hover text for a link: its destination, or why it won't open.
struct LinkTip(SharedString);

impl Render for LinkTip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .max_w(px(480.0))
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .bg(brand::panel_raised())
            .border_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.foreground)
            .child(self.0.clone())
    }
}

/// What links in a Markdown tab need to resolve and open.
#[derive(Clone)]
struct Links {
    dir: PathBuf,
    root: Option<PathBuf>,
    /// None for text shown outside a viewer, where a file link has nowhere to open.
    view: Option<WeakEntity<MarkdownView>>,
}

/// A run of inline text with one style.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    Code { lang: String, text: String },
    Quote(Vec<Block>),
    List { start: Option<u64>, items: Vec<Vec<Block>> },
    Rule,
    Table { head: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>> },
}

/// One open container while parsing.
enum Frame {
    Blocks(Vec<Block>),
    Quote(Vec<Block>),
    List {
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Item(Vec<Block>),
    /// `implicit`: text straight inside a list item (a tight list), with no paragraph tag.
    Inline {
        heading: Option<u8>,
        spans: Vec<Span>,
        implicit: bool,
    },
    Code {
        lang: String,
        text: String,
    },
    Table {
        head: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
        row: Vec<Vec<Span>>,
        cell: Vec<Span>,
        in_head: bool,
    },
}

#[derive(Default)]
struct Style {
    bold: usize,
    italic: usize,
    strike: usize,
    links: Vec<String>,
}

/// Markdown text as blocks. Images become their alt text; raw HTML is shown as text.
pub fn parse(text: &str) -> Vec<Block> {
    parse_with(text, false)
}

/// [`parse`] for a chat message: a line break in the text stays a line break, as people mean
/// it in chat, rather than joining the lines.
pub fn parse_chat(text: &str) -> Vec<Block> {
    parse_with(text, true)
}

fn parse_with(text: &str, chat: bool) -> Vec<Block> {
    let mut stack = vec![Frame::Blocks(Vec::new())];
    let mut style = Style::default();
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;

    fn push_block(stack: &mut [Frame], block: Block) {
        match stack.last_mut() {
            Some(Frame::Blocks(blocks) | Frame::Quote(blocks) | Frame::Item(blocks)) => blocks.push(block),
            Some(Frame::List { items, .. }) => items.push(vec![block]),
            _ => {},
        }
    }
    fn close_implicit(stack: &mut Vec<Frame>) {
        if matches!(stack.last(), Some(Frame::Inline { implicit: true, .. }))
            && let Some(Frame::Inline { spans, .. }) = stack.pop()
        {
            push_block(stack, Block::Paragraph(spans));
        }
    }
    fn push_span(stack: &mut Vec<Frame>, span: Span) {
        match stack.last_mut() {
            Some(Frame::Inline { spans, .. }) => spans.push(span),
            Some(Frame::Table { cell, .. }) => cell.push(span),
            Some(Frame::Code { text, .. }) => text.push_str(&span.text),
            _ => stack.push(Frame::Inline { heading: None, spans: vec![span], implicit: true }),
        }
    }
    let span = |text: String, style: &Style, code: bool| Span {
        text,
        bold: style.bold > 0,
        italic: style.italic > 0,
        code,
        strike: style.strike > 0,
        link: style.links.last().cloned(),
    };

    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(tag) => {
                let block_level = matches!(
                    tag,
                    Tag::Paragraph
                        | Tag::Heading { .. }
                        | Tag::BlockQuote(_)
                        | Tag::CodeBlock(_)
                        | Tag::List(_)
                        | Tag::Table(_)
                        | Tag::HtmlBlock
                );
                if block_level {
                    close_implicit(&mut stack);
                }
                match tag {
                    Tag::Paragraph => stack.push(Frame::Inline { heading: None, spans: Vec::new(), implicit: false }),
                    Tag::Heading { level, .. } => {
                        stack.push(Frame::Inline { heading: Some(level as u8), spans: Vec::new(), implicit: false })
                    },
                    Tag::BlockQuote(_) => stack.push(Frame::Quote(Vec::new())),
                    Tag::CodeBlock(kind) => {
                        let lang = match kind {
                            pulldown_cmark::CodeBlockKind::Fenced(lang) => lang.to_string(),
                            pulldown_cmark::CodeBlockKind::Indented => String::new(),
                        };
                        stack.push(Frame::Code { lang, text: String::new() })
                    },
                    Tag::List(start) => stack.push(Frame::List { start, items: Vec::new() }),
                    Tag::Item => stack.push(Frame::Item(Vec::new())),
                    Tag::Table(_) => stack.push(Frame::Table {
                        head: Vec::new(),
                        rows: Vec::new(),
                        row: Vec::new(),
                        cell: Vec::new(),
                        in_head: false,
                    }),
                    Tag::TableHead => {
                        if let Some(Frame::Table { in_head, .. }) = stack.last_mut() {
                            *in_head = true;
                        }
                    },
                    Tag::Strong => style.bold += 1,
                    Tag::Emphasis => style.italic += 1,
                    Tag::Strikethrough => style.strike += 1,
                    Tag::Link { dest_url, .. } => style.links.push(dest_url.to_string()),
                    _ => {},
                }
            },
            Event::End(end) => match end {
                TagEnd::Paragraph | TagEnd::Heading(_) => {
                    if let Some(Frame::Inline { heading, spans, .. }) = stack.pop() {
                        let block = match heading {
                            Some(level) => Block::Heading(level, spans),
                            None => Block::Paragraph(spans),
                        };
                        push_block(&mut stack, block);
                    }
                },
                TagEnd::BlockQuote(_) => {
                    close_implicit(&mut stack);
                    if let Some(Frame::Quote(blocks)) = stack.pop() {
                        push_block(&mut stack, Block::Quote(blocks));
                    }
                },
                TagEnd::CodeBlock => {
                    if let Some(Frame::Code { lang, text }) = stack.pop() {
                        push_block(&mut stack, Block::Code { lang, text: text.trim_end_matches('\n').to_string() });
                    }
                },
                TagEnd::Item => {
                    close_implicit(&mut stack);
                    if let Some(Frame::Item(blocks)) = stack.pop()
                        && let Some(Frame::List { items, .. }) = stack.last_mut()
                    {
                        items.push(blocks);
                    }
                },
                TagEnd::List(_) => {
                    close_implicit(&mut stack);
                    if let Some(Frame::List { start, items }) = stack.pop() {
                        push_block(&mut stack, Block::List { start, items });
                    }
                },
                TagEnd::TableCell => {
                    if let Some(Frame::Table { row, cell, .. }) = stack.last_mut() {
                        row.push(std::mem::take(cell));
                    }
                },
                TagEnd::TableHead => {
                    if let Some(Frame::Table { head, row, in_head, .. }) = stack.last_mut() {
                        *head = std::mem::take(row);
                        *in_head = false;
                    }
                },
                TagEnd::TableRow => {
                    if let Some(Frame::Table { rows, row, .. }) = stack.last_mut() {
                        rows.push(std::mem::take(row));
                    }
                },
                TagEnd::Table => {
                    if let Some(Frame::Table { head, rows, .. }) = stack.pop() {
                        push_block(&mut stack, Block::Table { head, rows });
                    }
                },
                TagEnd::Strong => style.bold = style.bold.saturating_sub(1),
                TagEnd::Emphasis => style.italic = style.italic.saturating_sub(1),
                TagEnd::Strikethrough => style.strike = style.strike.saturating_sub(1),
                TagEnd::Link => {
                    style.links.pop();
                },
                _ => {},
            },
            Event::Text(text) => push_span(&mut stack, span(text.to_string(), &style, false)),
            Event::Code(text) => push_span(&mut stack, span(text.to_string(), &style, true)),
            Event::Html(text) | Event::InlineHtml(text) => {
                push_span(&mut stack, span(text.trim_end().to_string(), &style, false))
            },
            Event::SoftBreak => push_span(&mut stack, span(if chat { "\n" } else { " " }.into(), &style, false)),
            Event::HardBreak => push_span(&mut stack, span("\n".into(), &style, false)),
            Event::Rule => {
                close_implicit(&mut stack);
                push_block(&mut stack, Block::Rule);
            },
            Event::TaskListMarker(done) => {
                push_span(&mut stack, span(if done { "☑ " } else { "☐ " }.into(), &style, false))
            },
            _ => {},
        }
    }
    close_implicit(&mut stack);
    match stack.into_iter().next() {
        Some(Frame::Blocks(blocks)) => blocks,
        _ => Vec::new(),
    }
}

/// Markdown text as plain words, one string per top-level block: no `#`, `**` or backticks,
/// links as their text, whitespace collapsed. A list is one string of its items (ordered ones
/// keep their numbers), a table one of its cells, a code block one of its lines. For a row,
/// a bell line or a notification, where blocks can't be drawn.
pub fn plain_blocks(text: &str) -> Vec<String> {
    parse(text).iter().map(plain_block).filter(|line| !line.is_empty()).collect()
}

/// [`plain_blocks`] as one line: a block that ends a sentence runs on with a space, any other
/// (a heading, a list) is set off with ` · `, so "Plan" and the paragraph under it don't read as
/// one sentence.
pub fn plain_line(text: &str) -> String {
    let mut line = String::new();
    for block in plain_blocks(text) {
        if !line.is_empty() {
            line.push_str(if line.ends_with(['.', '!', '?', ':', '…']) { " " } else { " · " });
        }
        line.push_str(&block);
    }
    line
}

/// The first block of [`plain_blocks`]: a title's words, without the paragraph after it.
pub fn plain_first(text: &str) -> String {
    plain_blocks(text).into_iter().next().unwrap_or_default()
}

/// `line` cut to `max` characters, with `…` when cut. Cut after stripping, so a cut never
/// leaves half a `**`.
pub fn clip(line: &str, max: usize) -> String {
    if line.chars().count() <= max {
        return line.to_string();
    }
    let mut cut: String = line.chars().take(max).collect::<String>().trim_end().to_string();
    cut.push('…');
    cut
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn plain_spans(spans: &[Span]) -> String {
    collapse(&spans.iter().map(|span| span.text.as_str()).collect::<String>())
}

fn plain_block(block: &Block) -> String {
    let joined = |parts: Vec<String>, by: &str| parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(by);
    match block {
        Block::Heading(_, spans) | Block::Paragraph(spans) => plain_spans(spans),
        Block::Code { text, .. } => collapse(text),
        Block::Quote(inner) => joined(inner.iter().map(plain_block).collect(), " "),
        Block::List { start, items } => joined(
            items
                .iter()
                .enumerate()
                .map(|(n, item)| {
                    let words = joined(item.iter().map(plain_block).collect(), " · ");
                    match start {
                        Some(first) if !words.is_empty() => format!("{}. {words}", first + n as u64),
                        _ => words,
                    }
                })
                .collect(),
            " · ",
        ),
        Block::Rule => String::new(),
        Block::Table { head, rows } => joined(
            head.iter().chain(rows.iter().flatten()).map(|cell| plain_spans(cell)).collect(),
            " · ",
        ),
    }
}

/// `untitled.md` in `dir`, or `untitled-2.md`, `untitled-3.md`, ... if taken.
pub fn untitled_path(dir: &Path) -> PathBuf {
    let first = dir.join("untitled.md");
    if !first.exists() {
        return first;
    }
    (2..).map(|n| dir.join(format!("untitled-{n}.md"))).find(|path| !path.exists()).unwrap_or(first)
}

pub struct MarkdownView {
    path: PathBuf,
    /// The text as last read or saved.
    saved: String,
    source: Entity<TextInput>,
    blocks: Vec<Block>,
    preview: bool,
    error: Option<String>,
    focus: FocusHandle,
    mono: SharedString,
    /// The company folder, which relative links may not leave.
    root: Option<PathBuf>,
    /// Generated text with no file behind it (Release notes): Preview only, nothing to save.
    read_only: bool,
    /// Where each link went when last drawn, or last found changed: a relative link turns on
    /// or off as its file comes and goes, which nothing notifies (see [`Self::recheck_links`]).
    links_drawn: Vec<LinkTarget>,
    _change: Subscription,
}

impl EventEmitter<OpenFile> for MarkdownView {}

impl MarkdownView {
    /// Opens `path` in Preview, or in Source when it is empty or doesn't exist yet (⌘S creates it).
    pub fn new(
        path: PathBuf,
        root: Option<PathBuf>,
        mono: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (text, error, preview) = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let preview = !text.trim().is_empty();
                (text, None, preview)
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (String::new(), None, false),
            Err(error) => (String::new(), Some(format!("Couldn't read the file: {error}")), true),
        };
        let source = cx.new(|cx| Textarea::new(cx).multi_line(12).placeholder("# Title"));
        source.update(cx, |input, cx| input.set_text(text.clone(), window, cx));
        let change = cx.subscribe(&source, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Change(text) = event {
                this.blocks = parse(text);
                cx.notify();
            }
        });
        Self {
            path,
            blocks: parse(&text),
            saved: text,
            source,
            preview,
            error,
            focus: cx.focus_handle(),
            mono,
            root,
            read_only: false,
            links_drawn: Vec::new(),
            _change: change,
        }
    }

    /// A read-only page of generated Markdown, titled `title`, not backed by a file.
    pub fn read_only(
        title: &str,
        text: String,
        mono: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::from_text(PathBuf::from(title), text, mono, window, cx);
        view.read_only = true;
        view.preview = true;
        view
    }

    fn from_text(path: PathBuf, text: String, mono: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source = cx.new(|cx| Textarea::new(cx).multi_line(12));
        source.update(cx, |input, cx| input.set_text(text.clone(), window, cx));
        let change = cx.subscribe(&source, |_, _, _: &InputEvent, _| {});
        Self {
            path,
            blocks: parse(&text),
            saved: text,
            source,
            preview: true,
            error: None,
            focus: cx.focus_handle(),
            mono,
            root: None,
            read_only: false,
            links_drawn: Vec::new(),
            _change: change,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn text(&self, cx: &App) -> String {
        self.source.read(cx).text().to_string()
    }

    pub fn dirty(&self, cx: &App) -> bool {
        !self.read_only && self.text(cx) != self.saved
    }

    pub fn title(&self, cx: &App) -> String {
        let name = self.path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        if self.dirty(cx) { format!("{name} •") } else { name }
    }

    fn save(&mut self, _: &Save, _window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let text = self.text(cx);
        // Atomic, and a symlink at the path is replaced rather than written through.
        match loomfox_core::write_atomic(&self.path, text.as_bytes()) {
            Ok(()) => {
                self.saved = text;
                self.error = None;
            },
            Err(error) => self.error = Some(format!("Couldn't save: {error}")),
        }
        cx.notify();
    }

    fn set_preview(&mut self, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.preview = preview;
        if preview {
            window.focus(&self.focus, cx);
        } else {
            let handle = self.source.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// Where the links in the text go now, in order.
    fn link_targets(&self) -> Vec<LinkTarget> {
        fn spans<'a>(spans: &'a [Span], out: &mut Vec<&'a str>) {
            out.extend(spans.iter().filter_map(|span| span.link.as_deref()));
        }
        fn blocks<'a>(list: &'a [Block], out: &mut Vec<&'a str>) {
            for block in list {
                match block {
                    Block::Heading(_, line) | Block::Paragraph(line) => spans(line, out),
                    Block::Quote(inner) => blocks(inner, out),
                    Block::List { items, .. } => items.iter().for_each(|item| blocks(item, out)),
                    Block::Table { head, rows } => {
                        head.iter().chain(rows.iter().flatten()).for_each(|cell| spans(cell, out));
                    },
                    Block::Code { .. } | Block::Rule => {},
                }
            }
        }
        let mut dests = Vec::new();
        blocks(&self.blocks, &mut dests);
        let dir = self.path.parent().unwrap_or(Path::new(""));
        dests.into_iter().map(|dest| classify_link(dest, dir, self.root.as_deref())).collect()
    }

    /// Draws the tab again when a link would now go somewhere else than where it went when
    /// drawn (its file was created or removed since). The Shell calls it as its refresh lands,
    /// since a cached tab isn't drawn again for that on its own.
    /// Kept as found, so a tab nobody sees (behind another) asks for one frame, not one each time.
    pub fn recheck_links(&mut self, cx: &mut Context<Self>) {
        if !self.preview {
            return;
        }
        let now = self.link_targets();
        if now != self.links_drawn {
            self.links_drawn = now;
            cx.notify();
        }
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.preview { self.focus.clone() } else { self.source.read(cx).focus_handle(cx) }
    }
}

impl Focusable for MarkdownView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Inline spans as one text element with a run per span; links are clickable.
fn spans_element(id: impl Into<gpui::ElementId>, spans: &[Span], colors: &Colors) -> AnyElement {
    let (base, code_bg) = (colors.fg, colors.code_bg);
    let mut text = String::new();
    let mut runs = Vec::new();
    let mut links: Vec<(Range<usize>, String, LinkTarget)> = Vec::new();
    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        let start = text.len();
        text.push_str(&span.text);
        let mut font = gpui::font(crate::tokens::fonts::SANS);
        if span.bold {
            font.weight = FontWeight::SEMIBOLD;
        }
        if span.italic {
            font.style = FontStyle::Italic;
        }
        let target =
            span.link.as_deref().map(|dest| classify_link(dest, &colors.links.dir, colors.links.root.as_deref()));
        let link = matches!(target, Some(LinkTarget::External(_) | LinkTarget::File(_)));
        let link_color = colors.link;
        let base = if target == Some(LinkTarget::Refused) { colors.muted } else { base };
        runs.push(TextRun {
            len: span.text.len(),
            font,
            color: if link { link_color } else { base },
            background_color: span.code.then_some(code_bg),
            underline: link.then(|| UnderlineStyle { thickness: px(1.0), color: Some(link_color), wavy: false }),
            strikethrough: span.strike.then(|| StrikethroughStyle { thickness: px(1.0), color: Some(base) }),
        });
        if let (Some(dest), Some(target)) = (&span.link, target) {
            links.push((start..text.len(), dest.clone(), target));
        }
    }
    let styled = StyledText::new(text).with_runs(runs);
    if links.is_empty() {
        return styled.into_any_element();
    }
    let ranges: Vec<Range<usize>> = links.iter().map(|(range, ..)| range.clone()).collect();
    let tips = links.clone();
    let view = colors.links.view.clone();
    InteractiveText::new(id, styled)
        .on_click(ranges, move |ix, _, cx| match links.get(ix).map(|(_, _, target)| target) {
            Some(LinkTarget::External(url)) => cx.open_url(url),
            Some(LinkTarget::File(path)) => {
                let path = path.clone();
                if let Some(view) = &view {
                    let _ = view.update(cx, |_, cx| cx.emit(OpenFile(path)));
                }
            },
            _ => {},
        })
        .tooltip(move |index, _, cx| {
            let (_, dest, target) = tips.iter().find(|(range, ..)| range.contains(&index))?;
            let text = match target {
                LinkTarget::Refused => format!("Link type not allowed: {dest}"),
                LinkTarget::File(path) => format!("Open {} in a tab", crate::shell::display_path(path)),
                LinkTarget::External(url) => url.clone(),
            };
            Some(AnyView::from(cx.new(|_| LinkTip(text.into()))))
        })
        .into_any_element()
}

struct Colors {
    fg: Hsla,
    muted: Hsla,
    border: Hsla,
    link: Hsla,
    code_bg: Hsla,
    links: Links,
    /// Small headings with no rule under them, for text set inside a card.
    compact: bool,
}

/// Markdown text shown in place (a card, not a file): the same blocks as the viewer's preview.
/// Links to the web still open; there is no folder for relative file links.
// No caller on this branch since the Skills page moved to the compact form; kept as the
// plain-heading variant for other in-place text.
#[allow(dead_code)]
pub fn render_text(text: &str, prefix: &str, cx: &gpui::App) -> Vec<AnyElement> {
    render_in_place(text, prefix, false, cx)
}

/// [`render_text`] with headings sized for a card (18px, then 14px) and no rule under them.
pub fn render_text_compact(text: &str, prefix: &str, cx: &gpui::App) -> Vec<AnyElement> {
    render_in_place(text, prefix, true, cx)
}

fn render_in_place(text: &str, prefix: &str, compact: bool, cx: &gpui::App) -> Vec<AnyElement> {
    let theme = cx.theme();
    let colors = Colors {
        fg: theme.foreground,
        muted: theme.muted_foreground,
        border: theme.border,
        link: brand::apricot(),
        code_bg: brand::panel_raised(),
        links: Links { dir: PathBuf::new(), root: None, view: None },
        compact,
    };
    render_blocks(&parse(text), prefix, &colors, &crate::tokens::fonts::mono(cx))
}

fn render_blocks(blocks: &[Block], prefix: &str, colors: &Colors, mono: &SharedString) -> Vec<AnyElement> {
    blocks
        .iter()
        .enumerate()
        .map(|(ix, block)| {
            let id = SharedString::from(format!("{prefix}-{ix}"));
            let inline = |spans: &[Span]| spans_element(id.clone(), spans, colors);
            match block {
                Block::Heading(level, spans) => {
                    let size = match (colors.compact, level) {
                        (true, 1 | 2) => 18.0,
                        (true, _) => 14.0,
                        (false, 1) => 26.0,
                        (false, 2) => 21.0,
                        (false, 3) => 17.0,
                        (false, _) => 15.0,
                    };
                    div()
                        .pt(px(if *level <= 2 { 10.0 } else { 6.0 }))
                        .text_size(px(size))
                        .line_height(px(size * 1.3))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(*level <= 2 && !colors.compact, |this| this.pb_1().border_b_1().border_color(colors.border))
                        .child(inline(spans))
                        .into_any_element()
                },
                Block::Paragraph(spans) => div().line_height(px(22.0)).child(inline(spans)).into_any_element(),
                Block::Code { lang, text } => div()
                    .relative()
                    .p_3()
                    .rounded(px(6.0))
                    .bg(colors.code_bg)
                    .font_family(mono.clone())
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .child(text.clone())
                    .when(!lang.is_empty(), |this| {
                        this.child(
                            div().absolute().top_1().right_2().text_xs().text_color(colors.muted).child(lang.clone()),
                        )
                    })
                    .into_any_element(),
                Block::Quote(inner) => div()
                    .pl_3()
                    .border_l_2()
                    .border_color(colors.border)
                    .text_color(colors.muted)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(render_blocks(inner, &id, colors, mono))
                    .into_any_element(),
                Block::List { start, items } => div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(items.iter().enumerate().map(|(n, item)| {
                        let marker = match start {
                            Some(first) => format!("{}.", first + n as u64),
                            None => "•".to_string(),
                        };
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_none().min_w(px(18.0)).text_color(colors.muted).child(marker))
                            .child(div().flex_1().min_w_0().flex().flex_col().gap_1().children(render_blocks(
                                item,
                                &format!("{id}-{n}"),
                                colors,
                                mono,
                            )))
                    }))
                    .into_any_element(),
                Block::Rule => div().my_2().h(px(1.0)).bg(colors.border).into_any_element(),
                Block::Table { head, rows } => {
                    let cell = |spans: &[Span], key: String, bold: bool| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .when(bold, |this| this.font_weight(FontWeight::SEMIBOLD))
                            .child(spans_element(key, spans, colors))
                    };
                    div()
                        .flex()
                        .flex_col()
                        .border_1()
                        .border_color(colors.border)
                        .rounded(px(6.0))
                        .child(div().flex().bg(colors.code_bg).children(
                            head.iter().enumerate().map(|(c, spans)| cell(spans, format!("{id}-h{c}"), true)),
                        ))
                        .children(rows.iter().enumerate().map(|(r, row)| {
                            div().flex().border_t_1().border_color(colors.border).children(
                                row.iter().enumerate().map(|(c, spans)| cell(spans, format!("{id}-{r}-{c}"), false)),
                            )
                        }))
                        .into_any_element()
                },
            }
        })
        .collect()
}

impl Render for MarkdownView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("MarkdownView");
        let theme = cx.theme().clone();
        let colors = Colors {
            fg: theme.foreground,
            muted: theme.muted_foreground,
            border: theme.border,
            link: brand::apricot(),
            code_bg: brand::panel_raised(),
            links: Links {
                dir: self.path.parent().map(Path::to_path_buf).unwrap_or_default(),
                root: self.root.clone(),
                view: Some(cx.entity().downgrade()),
            },
            compact: false,
        };
        let toggle = |id: &'static str, label: &'static str, on: bool, preview: bool, cx: &mut Context<Self>| {
            Button::new(id, label)
                .variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                .size(ButtonSize::Sm)
                .on_click(cx.listener(move |this, _, window, cx| this.set_preview(preview, window, cx)))
        };
        let dirty = self.dirty(cx);
        let toolbar =
            div()
                .flex_none()
                .h(px(36.0))
                .px_3()
                .flex()
                .items_center()
                .gap_1()
                .border_b_1()
                .border_color(theme.border)
                .when(!self.read_only, |this| {
                    this.child(toggle("md-preview", "Preview", self.preview, true, cx)).child(toggle(
                        "md-source",
                        "Source",
                        !self.preview,
                        false,
                        cx,
                    ))
                })
                .child(
                    div().ml_2().flex_1().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(
                        if self.read_only { "Read-only".into() } else { crate::shell::display_path(&self.path) },
                    ),
                )
                .when_some(self.error.clone(), |this, error| {
                    this.child(div().text_xs().text_color(theme.destructive).child(error))
                })
                .when(!self.read_only, |this| {
                    this.child(
                        Button::new("md-save", if dirty { "Save ⌘S" } else { "Saved" })
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Sm)
                            .disabled(!dirty)
                            .on_click(cx.listener(|this, _, window, cx| this.save(&Save, window, cx))),
                    )
                });
        let body = if self.preview {
            self.links_drawn = self.link_targets();
            let blocks = render_blocks(&self.blocks, "md", &colors, &self.mono);
            div().id("md-preview-body").flex_1().min_h_0().overflow_y_scroll().child(
                div()
                    .max_w(px(760.0))
                    .px_8()
                    .py_6()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_sm()
                    .text_color(theme.foreground)
                    .when(self.blocks.is_empty(), |this| {
                        this.child(
                            div().text_color(theme.muted_foreground).child("Empty file. Switch to Source to write."),
                        )
                    })
                    .children(blocks),
            )
        } else {
            div()
                .id("md-source-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4()
                .font_family(self.mono.clone())
                .child(self.source.clone())
        };
        div()
            .key_context("Markdown")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::save))
            .debug_selector(|| "markdown-view".into())
            // Full size: a cached tab is laid out on its own in its bounds.
            .size_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(theme.background)
            .child(toolbar)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Span {
        Span { text: text.into(), ..Span::default() }
    }

    #[test]
    fn parses_headings_lists_code_quotes_and_tables() {
        let blocks = parse(
            "# Title\n\nSome **bold** and `code` with [a link](https://x.dev).\n\n- one\n- two\n\n\
             1. first\n\n```rust\nfn main() {}\n```\n\n> quoted\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
        );
        assert_eq!(blocks[0], Block::Heading(1, vec![plain("Title")]));
        let Block::Paragraph(spans) = &blocks[1] else { panic!("{:?}", blocks[1]) };
        assert!(spans.iter().any(|span| span.bold && span.text == "bold"));
        assert!(spans.iter().any(|span| span.code && span.text == "code"));
        assert!(spans.iter().any(|span| span.link.as_deref() == Some("https://x.dev")));
        assert_eq!(
            blocks[2],
            Block::List {
                start: None,
                items: vec![vec![Block::Paragraph(vec![plain("one")])], vec![Block::Paragraph(vec![plain("two")])]]
            }
        );
        assert!(matches!(&blocks[3], Block::List { start: Some(1), .. }));
        assert_eq!(blocks[4], Block::Code { lang: "rust".into(), text: "fn main() {}".into() });
        assert_eq!(blocks[5], Block::Quote(vec![Block::Paragraph(vec![plain("quoted")])]));
        assert_eq!(blocks[6], Block::Rule);
        assert_eq!(
            blocks[7],
            Block::Table {
                head: vec![vec![plain("a")], vec![plain("b")]],
                rows: vec![vec![vec![plain("1")], vec![plain("2")]]]
            }
        );
    }

    #[test]
    fn chat_text_keeps_its_line_breaks() {
        assert_eq!(parse("one\ntwo"), vec![Block::Paragraph(vec![plain("one"), plain(" "), plain("two")])]);
        assert_eq!(parse_chat("one\ntwo"), vec![Block::Paragraph(vec![plain("one"), plain("\n"), plain("two")])]);
    }

    #[test]
    fn only_web_and_mail_links_reach_the_os() {
        let dir = Path::new("/tmp");
        for allowed in ["https://example.com/a", "HTTP://example.com", "mailto:fox@example.com"] {
            assert!(matches!(classify_link(allowed, dir, None), LinkTarget::External(_)), "{allowed}");
        }
        for refused in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "vscode://file/x",
            "x-apple.systempreferences:com.apple.preference.security",
            "ssh://host",
            "data:text/html,hi",
            "#section",
            "notes.md",
        ] {
            assert_eq!(classify_link(refused, dir, None), LinkTarget::Refused, "{refused}");
        }
    }

    #[test]
    fn relative_links_stay_inside_the_company_folder() {
        let outer = tempfile::tempdir().unwrap();
        let company = outer.path().join("company");
        let docs = company.join("projects/docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("next.md"), "x").unwrap();
        std::fs::write(company.join("company.toml"), "x").unwrap();
        std::fs::write(outer.path().join("secret.txt"), "x").unwrap();
        let root = Some(company.as_path());
        let file = |path: PathBuf| LinkTarget::File(path.real_path().unwrap());
        assert_eq!(classify_link("next.md#part", &docs, root), file(docs.join("next.md")));
        assert_eq!(classify_link("../../company.toml", &docs, root), file(company.join("company.toml")));
        assert_eq!(classify_link("../../../secret.txt", &docs, root), LinkTarget::Refused);
        let absolute = outer.path().join("secret.txt").display().to_string();
        assert_eq!(classify_link(&absolute, &docs, root), LinkTarget::Refused);
        assert_eq!(classify_link("missing.md", &docs, root), LinkTarget::Refused);
        assert_eq!(classify_link("//evil.example/x", &docs, root), LinkTarget::Refused);
    }

    #[test]
    fn plain_text_drops_the_markdown_syntax() {
        assert_eq!(plain_line("# Ranked fixable issues"), "Ranked fixable issues");
        assert_eq!(plain_line("### Third"), "Third");
        assert_eq!(plain_line("It is **15 commits behind** and _stale_"), "It is 15 commits behind and stale");
        assert_eq!(plain_line("Run `git fetch` first"), "Run git fetch first");
        assert_eq!(plain_line("See [the issue list](https://x.dev/issues) now"), "See the issue list now");
        assert_eq!(plain_line("- one\n- two"), "one · two");
        assert_eq!(plain_line("1. first\n2. second"), "1. first · 2. second");
        assert_eq!(plain_line("- **Build**\n  - `forge build` fails\n    - root cause\n- Docs"), "Build · forge build fails · root cause · Docs");
        assert_eq!(plain_line("```rust\nfn main() {\n    run();\n}\n```"), "fn main() { run(); }");
        assert_eq!(plain_line("> quoted **words**"), "quoted words");
        assert_eq!(plain_line("| a | b |\n|---|---|\n| 1 | 2 |"), "a · b · 1 · 2");
        assert_eq!(plain_line("one\n   two\n\n---\n\nthree"), "one two · three");
        assert_eq!(plain_line("# Plan\n\nShip it today.\n\nThen rest."), "Plan · Ship it today. Then rest.");
        assert_eq!(plain_line("Plain words stay. #412 and snake_case_name too."), "Plain words stay. #412 and snake_case_name too.");
        assert_eq!(plain_line(""), "");
    }

    #[test]
    fn the_first_plain_block_is_a_title() {
        assert_eq!(plain_first("# Ranked fixable issues in 0xtlt/forge (task 4)\n\nI went through **all** of them."), "Ranked fixable issues in 0xtlt/forge (task 4)");
        assert_eq!(plain_first("\n\n  \n"), "");
        assert_eq!(plain_blocks("# Head\n\nBody **bold**\n\n- a\n- b"), ["Head", "Body bold", "a · b"]);
    }

    #[test]
    fn clipping_happens_after_stripping() {
        assert_eq!(clip("short", 10), "short");
        assert_eq!(clip(&plain_line("**15 commits behind** upstream"), 18), "15 commits behind…");
        assert_eq!(clip("añb", 2), "añ…");
    }

    #[test]
    fn untitled_names_do_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(untitled_path(dir.path()), dir.path().join("untitled.md"));
        std::fs::write(dir.path().join("untitled.md"), "x").unwrap();
        std::fs::write(dir.path().join("untitled-2.md"), "x").unwrap();
        assert_eq!(untitled_path(dir.path()), dir.path().join("untitled-3.md"));
    }
}
