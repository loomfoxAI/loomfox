//! A chat message's text: Markdown (bold, italic, inline code, code blocks, lists, quotes,
//! links), with @mentions, task ids and bare web addresses as links, every line selectable.
//!
//! The blocks come from [`markdown::parse_chat`]; each run of inline text is one selectable
//! piece (see [`selectable_text`]) whose links open a bot's page, a task, or the browser.
//! Headings are set at body size: a bot's "# Plan" reads as a bold line, not a title.

use std::ops::Range;
use std::rc::Rc;

use gpui::{AnyElement, Context, FontStyle, FontWeight, HighlightStyle, Hsla, SharedString, StrikethroughStyle, StyledText, div, prelude::*, px};
use loomfox_core::channel;

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::organisms::markdown::{self, Block, LinkTarget, Span};
use crate::shell::organisms::selectable_text;
use crate::shell::pages::channels::mention_ranges;
use crate::shell::templates::companies::Page;
use crate::tokens::brand;
use crate::tokens::icons::SQUARE_CHECK;
use crate::tokens::theme::Theme;

/// Where a link in a message goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A web or mail address, opened by the OS.
    Url(String),
    /// A bot's page, by its id.
    Bot(String),
    /// A task, by its short id (`OPN-1`).
    Task(String),
}

/// How a stretch of a message's text is marked, beyond its Markdown style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// An @mention: of a bot (its id: a link to its page), or of you or the channel (no link).
    Mention(Option<String>),
    Link(Target),
    /// A Markdown link to something chat won't open (a file, `javascript:` …): shown muted.
    Refused,
}

/// One piece of inline text: its words, the Markdown style of each span, and what is marked.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub spans: Vec<(Range<usize>, Span)>,
    pub marks: Vec<(Range<usize>, Mark)>,
}

impl Inline {
    /// The links in order, with where each goes.
    pub fn links(&self) -> Vec<(Range<usize>, Target)> {
        self.marks
            .iter()
            .filter_map(|(range, mark)| match mark {
                Mark::Link(target) => Some((range.clone(), target.clone())),
                Mark::Mention(Some(id)) => Some((range.clone(), Target::Bot(id.clone()))),
                _ => None,
            })
            .collect()
    }
}

/// Who and what a message can name: `known` are bot ids and names as typed after `@`, `bot`
/// turns one of them into a bot id, `is_task` says whether a task id is one of the company's.
pub struct Names<'a> {
    pub known: &'a [String],
    pub bot: &'a dyn Fn(&str) -> Option<String>,
    pub is_task: &'a dyn Fn(&str) -> bool,
}

/// `spans` as one piece of text, marked: Markdown links first, then (outside code and links)
/// web addresses, @mentions and the company's task ids. Unknown task ids stay plain.
pub fn inline(spans: &[Span], names: &Names) -> Inline {
    // The parser splits text at would-be emphasis (`a_(b)`): joined again, an address is whole.
    let mut joined: Vec<Span> = Vec::new();
    for span in spans.iter().filter(|span| !span.text.is_empty()) {
        match joined.last_mut() {
            Some(last) if Span { text: String::new(), ..last.clone() } == Span { text: String::new(), ..span.clone() } => last.text.push_str(&span.text),
            _ => joined.push(span.clone()),
        }
    }
    let mut out = Inline::default();
    for span in &joined {
        let start = out.text.len();
        out.text.push_str(&span.text);
        let range = start..out.text.len();
        out.spans.push((range.clone(), span.clone()));
        if span.code {
            continue;
        }
        if let Some(dest) = &span.link {
            let mark = match markdown::classify_link(dest, std::path::Path::new(""), None) {
                LinkTarget::External(url) => Mark::Link(Target::Url(url)),
                _ => Mark::Refused,
            };
            out.marks.push((range, mark));
            continue;
        }
        let text = span.text.as_str();
        let mut marks: Vec<(Range<usize>, Mark)> = url_ranges(text)
            .into_iter()
            .map(|range| {
                let url = text[range.clone()].to_string();
                (range, Mark::Link(Target::Url(url)))
            })
            .collect();
        let free = |range: &Range<usize>, marks: &[(Range<usize>, Mark)]| {
            !marks.iter().any(|(taken, _)| taken.start < range.end && range.start < taken.end)
        };
        for range in mention_ranges(text, names.known) {
            if free(&range, &marks) {
                let bot = (names.bot)(&text[range.start + 1..range.end]);
                marks.push((range, Mark::Mention(bot)));
            }
        }
        for range in channel::task_id_ranges(text) {
            if free(&range, &marks) && (names.is_task)(&text[range.clone()]) {
                let id = text[range.clone()].to_string();
                marks.push((range, Mark::Link(Target::Task(id))));
            }
        }
        marks.sort_by_key(|(range, _)| range.start);
        out.marks.extend(marks.into_iter().map(|(range, mark)| (start + range.start..start + range.end, mark)));
    }
    out
}

/// A task id's glyph in a message's text.
const TASK_ICON: f32 = 13.0;

/// `inline` with [`selectable_text::ICON_ROOM`] before each task link, and where each room
/// starts, for the task's glyph: every range after a room moves along by it.
pub fn with_task_icon_room(inline: Inline) -> (Inline, Vec<usize>) {
    let at: Vec<usize> = inline.marks.iter().filter(|(_, mark)| matches!(mark, Mark::Link(Target::Task(_)))).map(|(range, _)| range.start).collect();
    if at.is_empty() {
        return (inline, at);
    }
    let room = selectable_text::ICON_ROOM;
    let before = |ix: usize, with: bool| ix + room.len() * at.iter().filter(|p| **p < ix || (with && **p == ix)).count();
    let mut text = String::with_capacity(inline.text.len() + room.len() * at.len());
    let mut from = 0;
    for p in &at {
        text.push_str(&inline.text[from..*p]);
        text.push_str(room);
        from = *p;
    }
    text.push_str(&inline.text[from..]);
    let spans = inline.spans.into_iter().map(|(range, span)| (before(range.start, false)..before(range.end, false), span)).collect();
    let marks = inline
        .marks
        .into_iter()
        .map(|(range, mark)| {
            let task = matches!(mark, Mark::Link(Target::Task(_)));
            (before(range.start, task)..before(range.end, false), mark)
        })
        .collect();
    let rooms = at.iter().map(|p| before(*p, false)).collect();
    (Inline { text, spans, marks }, rooms)
}

/// A table cell's narrowest and widest: a cell keeps short words whole, and a long one wraps
/// within this rather than stretching its row.
const TABLE_CELL_MIN: f32 = 120.0;
const TABLE_CELL_MAX: f32 = 360.0;

/// A document heading's text size by its level: a title (H1) above a section (H2) above a
/// subsection (H3); deeper levels are a bold line at body size (`None`).
pub(in crate::shell) fn heading_size(level: u8) -> Option<f32> {
    match level {
        1 => Some(19.0),
        2 => Some(16.5),
        3 => Some(15.0),
        _ => None,
    }
}

/// Where `text` has bare web addresses (`https://…`, `http://…`) as words: up to a space or a
/// character that isn't ASCII, without the punctuation that ends a sentence or a bracket the
/// address didn't open.
pub fn url_ranges(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("http").map(|ix| from + ix) {
        from = at + 4;
        let rest = &text[at..];
        let scheme = if rest.starts_with("https://") {
            8
        } else if rest.starts_with("http://") {
            7
        } else {
            continue;
        };
        if text[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric()) {
            continue;
        }
        let end = rest.find(|c: char| c.is_whitespace() || !c.is_ascii() || matches!(c, '<' | '>' | '"' | '`')).unwrap_or(rest.len());
        let mut url = &rest[..end];
        loop {
            let trimmed = url.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*', '_']);
            let unopened = |close: char, open: char| trimmed.ends_with(close) && trimmed.matches(open).count() < trimmed.matches(close).count();
            let trimmed = if unopened(')', '(') || unopened(']', '[') { &trimmed[..trimmed.len() - 1] } else { trimmed };
            if trimmed.len() == url.len() {
                break;
            }
            url = trimmed;
        }
        if url.len() > scheme {
            found.push(at..at + url.len());
        }
        from = at + end.max(4);
    }
    found
}

/// Highlights for a piece's text, sorted and not overlapping.
type Highlights = Vec<(Range<usize>, HighlightStyle)>;

/// The highlights for `inline`, and the code ranges (set in `mono`).
fn styles(inline: &Inline, muted: Hsla) -> (Highlights, Vec<Range<usize>>) {
    let mut cuts: Vec<usize> = inline.spans.iter().flat_map(|(range, _)| [range.start, range.end]).collect();
    cuts.extend(inline.marks.iter().flat_map(|(range, _)| [range.start, range.end]));
    cuts.sort_unstable();
    cuts.dedup();
    let mut highlights = Vec::new();
    for pair in cuts.windows(2) {
        let range = pair[0]..pair[1];
        let Some((_, span)) = inline.spans.iter().find(|(at, _)| at.start <= range.start && range.end <= at.end) else { continue };
        let mark = inline.marks.iter().find(|(at, _)| at.start <= range.start && range.end <= at.end).map(|(_, mark)| mark);
        let color = match mark {
            Some(Mark::Mention(_)) => Some(brand::fox_orange()),
            Some(Mark::Link(_)) => Some(brand::apricot()),
            Some(Mark::Refused) => Some(muted),
            None => None,
        };
        let style = HighlightStyle {
            color,
            font_weight: span.bold.then_some(FontWeight::SEMIBOLD),
            font_style: span.italic.then_some(FontStyle::Italic),
            background_color: span.code.then(brand::panel_raised),
            strikethrough: span.strike.then(|| StrikethroughStyle { thickness: px(1.0), color: None }),
            ..Default::default()
        };
        if style != HighlightStyle::default() {
            highlights.push((range, style));
        }
    }
    let code = inline.spans.iter().filter(|(_, span)| span.code).map(|(range, _)| range.clone()).collect();
    (highlights, code)
}

/// What a company's messages can name, gathered once per message.
struct Lookup {
    known: Vec<String>,
    bots: Vec<(String, String)>,
    tasks: Vec<String>,
}

impl Lookup {
    fn new(company: Option<&CompanyView>, text: &str) -> Self {
        let bots: Vec<(String, String)> = company.map(|company| company.profiles.iter().map(|fox| (fox.id.clone(), fox.name.clone())).collect()).unwrap_or_default();
        let known = bots.iter().flat_map(|(id, name)| [id.clone(), name.clone()]).collect();
        // Only the ids this message names, checked against the company's tasks.
        let tasks = company
            .map(|company| {
                channel::task_ids(text)
                    .into_iter()
                    .filter(|id| company.task_rows().any(|row| row.task.as_ref().and_then(|task| task.id.as_deref()) == Some(id.as_str())))
                    .collect()
            })
            .unwrap_or_default();
        Self { known, bots, tasks }
    }

    fn bot(&self, word: &str) -> Option<String> {
        self.bots.iter().find(|(id, name)| id.eq_ignore_ascii_case(word) || name.eq_ignore_ascii_case(word)).map(|(id, _)| id.clone())
    }
}

impl Shell {
    /// `text`, a message of `company`'s, as Markdown with links. `key` names its pieces in the
    /// selection; they are `{key}-…`.
    pub(in crate::shell) fn chat_text(&self, key: &str, text: &str, company: Option<&CompanyView>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        self.markdown_text(key, text, company, false, theme, cx)
    }

    /// [`Shell::chat_text`] for a document (a task's description): headings by their level,
    /// a title above its sections (see [`heading_size`]), the rest as in chat.
    pub(in crate::shell) fn doc_text(&self, key: &str, text: &str, company: Option<&CompanyView>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        self.markdown_text(key, text, company, true, theme, cx)
    }

    fn markdown_text(&self, key: &str, text: &str, company: Option<&CompanyView>, sized: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let lookup = Lookup::new(company, text);
        let blocks = markdown::parse_chat(text);
        div().flex().flex_col().gap_1().min_w_0().children(self.chat_blocks(&blocks, key, &lookup, sized, theme, cx)).into_any_element()
    }

    fn chat_blocks(&self, blocks: &[Block], key: &str, lookup: &Lookup, sized: bool, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        blocks
            .iter()
            .enumerate()
            .map(|(ix, block)| {
                let key = format!("{key}-{ix}");
                match block {
                    // In chat, body size: a heading in a message is a bold line. In a document,
                    // sized by level.
                    Block::Heading(level, spans) => div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .when_some(heading_size(*level).filter(|_| sized), |this, size| this.mt_1().text_size(px(size)).line_height(px(size * 1.3)))
                        .child(self.chat_piece(key, spans, lookup, !sized, theme, cx))
                        .into_any_element(),
                    Block::Paragraph(spans) => div().child(self.chat_piece(key, spans, lookup, !sized, theme, cx)).into_any_element(),
                    Block::Code { lang, text } => self.code_block(&key, Some(lang.as_str()).filter(|lang| !lang.is_empty()), text, theme, cx),
                    Block::Quote(inner) => div()
                        .pl_3()
                        .border_l_2()
                        .border_color(theme.border)
                        .text_color(theme.muted_foreground)
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(self.chat_blocks(inner, &key, lookup, sized, theme, cx))
                        .into_any_element(),
                    Block::List { start, items } => div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .children(items.iter().enumerate().map(|(n, item)| {
                            let marker = match start {
                                Some(first) => format!("{}.", first + n as u64),
                                None => "•".to_string(),
                            };
                            div()
                                .flex()
                                .gap_2()
                                .child(div().flex_none().min_w(px(14.0)).text_color(theme.muted_foreground).child(marker))
                                .child(div().flex_1().min_w_0().flex().flex_col().gap_0p5().children(self.chat_blocks(item, &format!("{key}-{n}"), lookup, sized, theme, cx)))
                        }))
                        .into_any_element(),
                    Block::Rule => div().my_1().h(px(1.0)).bg(theme.border).into_any_element(),
                    Block::Table { head, rows } => {
                        // Cells keep their words whole; a table wider than its column scrolls
                        // inside its own box rather than widening the column.
                        let cell = |spans: &[Span], key: String, bold: bool, cx: &mut Context<Self>| {
                            div()
                                .flex_1()
                                .flex_shrink_0()
                                .min_w(px(TABLE_CELL_MIN))
                                .max_w(px(TABLE_CELL_MAX))
                                .px_2()
                                .py_1()
                                .when(bold, |this| this.font_weight(FontWeight::SEMIBOLD))
                                .child(self.chat_piece(key, spans, lookup, !sized, theme, cx))
                        };
                        let head = div().flex().bg(brand::panel_raised()).children(head.iter().enumerate().map(|(c, spans)| cell(spans, format!("{key}-h{c}"), true, cx)).collect::<Vec<_>>());
                        let rows: Vec<AnyElement> = rows
                            .iter()
                            .enumerate()
                            .map(|(r, row)| {
                                let cells: Vec<_> = row.iter().enumerate().map(|(c, spans)| cell(spans, format!("{key}-{r}-{c}"), false, cx)).collect();
                                div().flex().border_t_1().border_color(theme.border).children(cells).into_any_element()
                            })
                            .collect();
                        let table = div().flex_none().min_w_full().flex().flex_col().border_1().border_color(theme.border).rounded(px(6.0)).child(head).children(rows);
                        div().id(SharedString::from(format!("{key}-table"))).w_full().min_w_0().overflow_x_scroll().child(table).into_any_element()
                    },
                }
            })
            .collect()
    }

    /// One selectable piece of inline text, its links clickable.
    /// In chat (`task_icons`), a task's id has its square-check glyph before it.
    fn chat_piece(&self, key: String, spans: &[Span], lookup: &Lookup, task_icons: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let bot = |word: &str| lookup.bot(word);
        let is_task = |id: &str| lookup.tasks.iter().any(|task| task == id);
        let inline = inline(spans, &Names { known: &lookup.known, bot: &bot, is_task: &is_task });
        let (inline, rooms) = if task_icons { with_task_icon_room(inline) } else { (inline, Vec::new()) };
        let glyphs = rooms.into_iter().map(|at| (at, SQUARE_CHECK, brand::apricot(), px(TASK_ICON))).collect();
        let (highlights, _) = styles(&inline, theme.muted_foreground);
        let links = inline.links();
        let underlines: Vec<(Range<usize>, Hsla)> = links
            .iter()
            .map(|(range, target)| (range.clone(), if matches!(target, Target::Bot(_)) { brand::fox_orange() } else { brand::apricot() }))
            .collect();
        let styled = StyledText::new(SharedString::from(inline.text))
            .with_highlights(highlights);
        let shell = cx.entity().downgrade();
        let targets: Vec<Target> = links.into_iter().map(|(_, target)| target).collect();
        selectable_text::text(&self.ch.select, key, styled)
            .glyphs(glyphs)
            .links(
                underlines,
                Rc::new(move |ix, window, cx| match targets.get(ix) {
                    Some(Target::Url(url)) => cx.open_url(url),
                    Some(Target::Bot(id)) => {
                        let id = id.clone();
                        let _ = shell.update(cx, |this, cx| this.go(Page::Worker(id), cx));
                    },
                    Some(Target::Task(id)) => {
                        let id = id.clone();
                        let _ = shell.update(cx, |this, cx| this.open_task_id(&id, window, cx));
                    },
                    None => {},
                }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::organisms::selectable_text::copied_text;

    fn names_for<'a>(known: &'a [String], bot: &'a dyn Fn(&str) -> Option<String>, is_task: &'a dyn Fn(&str) -> bool) -> Names<'a> {
        Names { known, bot, is_task }
    }

    #[test]
    fn a_documents_headings_step_down_by_level() {
        let body = 14.0;
        let sizes: Vec<f32> = (1..=4).map(|level| heading_size(level).unwrap_or(body)).collect();
        assert!(sizes[0] > sizes[1] && sizes[1] > sizes[2] && sizes[2] > sizes[3], "{sizes:?}");
        assert_eq!(heading_size(6), None);
    }

    fn paragraph(text: &str) -> Vec<Span> {
        match markdown::parse_chat(text).into_iter().next() {
            Some(Block::Paragraph(spans)) => spans,
            other => panic!("{other:?}"),
        }
    }

    fn fixture() -> (Vec<String>, impl Fn(&str) -> Option<String>, impl Fn(&str) -> bool) {
        let known = vec!["fern".to_string(), "Fern Ito".to_string(), "kit".to_string()];
        let bot = |word: &str| ["fern", "kit"].iter().find(|id| id.eq_ignore_ascii_case(word)).map(|id| id.to_string());
        let is_task = |id: &str| id == "OPN-1";
        (known, bot, is_task)
    }

    #[test]
    fn fenced_code_is_a_code_block_between_words() {
        let blocks = markdown::parse_chat("Here is the line:\n\n```tsx\nexport const a =\n  \"b\"\n```\nThat's it.");
        assert_eq!(blocks[1], Block::Code { lang: "tsx".into(), text: "export const a =\n  \"b\"".into() });
        assert!(matches!(&blocks[2], Block::Paragraph(spans) if spans[0].text == "That's it."));
        // An unclosed fence runs to the end.
        assert_eq!(markdown::parse_chat("```\nls"), [Block::Code { lang: String::new(), text: "ls".into() }]);
    }

    #[test]
    fn a_mention_is_a_link_to_that_bot() {
        let (known, bot, is_task) = fixture();
        let names = names_for(&known, &bot, &is_task);
        let got = inline(&paragraph("thanks @Fern, and @you and @channel"), &names);
        let marked: Vec<(&str, &Mark)> = got.marks.iter().map(|(range, mark)| (&got.text[range.clone()], mark)).collect();
        assert_eq!(marked, [("@Fern", &Mark::Mention(Some("fern".into()))), ("@you", &Mark::Mention(None)), ("@channel", &Mark::Mention(None))]);
        assert_eq!(got.links().iter().map(|(_, target)| target.clone()).collect::<Vec<_>>(), [Target::Bot("fern".into())]);
    }

    /// A task link gets room for its glyph before it; the other ranges move along, and copied
    /// text has no trace of the room.
    #[test]
    fn a_task_link_has_room_for_its_glyph() {
        let (known, bot, is_task) = fixture();
        let names = names_for(&known, &bot, &is_task);
        let (got, rooms) = with_task_icon_room(inline(&paragraph("see OPN-1 and **OPN-1** later"), &names));
        let room = selectable_text::ICON_ROOM;
        assert_eq!(got.text, format!("see {room}OPN-1 and {room}OPN-1 later"));
        let links: Vec<&str> = got.links().iter().map(|(range, _)| &got.text[range.clone()]).collect();
        assert_eq!(links, ["OPN-1", "OPN-1"]);
        assert_eq!(rooms.iter().map(|at| &got.text[*at..*at + room.len()]).collect::<Vec<_>>(), [room, room]);
        let bold = got.spans.iter().find(|(_, span)| span.bold).map(|(range, _)| &got.text[range.clone()]);
        assert_eq!(bold, Some(format!("{room}OPN-1").as_str()), "the room takes its span's style");
        assert_eq!(copied_text(&[got.text.as_str()], (0, 0), (0, got.text.len())), "see OPN-1 and OPN-1 later");
        let (plain, none) = with_task_icon_room(inline(&paragraph("no tasks here"), &names));
        assert_eq!((plain.text.as_str(), none.len()), ("no tasks here", 0));
    }

    #[test]
    fn inline_links_recognize_task_ids_urls_and_mentions() {
        let (known, bot, is_task) = fixture();
        let names = names_for(&known, &bot, &is_task);
        let cases: [(&str, Vec<(&str, Target)>); 3] = [
            (
                "OPN-1 is done; OPN-1 again; ZZZ-9 is not ours",
                vec![("OPN-1", Target::Task("OPN-1".into())), ("OPN-1", Target::Task("OPN-1".into()))],
            ),
            (
                "See [the PR](https://github.com/loomfoxAI/loomfox/pull/120) or https://example.com/a_(b). Not `https://x.dev` or [this](file:///etc/passwd).",
                vec![
                    ("the PR", Target::Url("https://github.com/loomfoxAI/loomfox/pull/120".into())),
                    ("https://example.com/a_(b)", Target::Url("https://example.com/a_(b)".into())),
                ],
            ),
            (
                "https://x.dev/@fern/OPN-1 then @kit",
                vec![
                    ("https://x.dev/@fern/OPN-1", Target::Url("https://x.dev/@fern/OPN-1".into())),
                    ("@kit", Target::Bot("kit".into())),
                ],
            ),
        ];
        for (input, want) in cases {
            let got = inline(&paragraph(input), &names);
            let links: Vec<(&str, Target)> = got.links().into_iter().map(|(range, target)| (&got.text[range], target)).collect();
            assert_eq!(links, want, "{input}");
            if input.contains("file:///etc/passwd") {
                assert!(got.marks.iter().any(|(range, mark)| *mark == Mark::Refused && &got.text[range.clone()] == "this"));
            }
        }
    }

    #[test]
    fn addresses_end_before_sentence_punctuation_and_korean() {
        let text = "(see https://a.dev/x), https://b.dev/y. https://c.dev에서 http://d.dev? xhttps://no.dev https://";
        let found: Vec<&str> = url_ranges(text).into_iter().map(|range| &text[range]).collect();
        assert_eq!(found, ["https://a.dev/x", "https://b.dev/y", "https://c.dev", "http://d.dev"]);
    }

    #[test]
    fn styles_cover_formatted_text_on_character_boundaries() {
        let (known, bot, is_task) = fixture();
        let names = names_for(&known, &bot, &is_task);
        let got = inline(&paragraph("**굵게** 그리고 `코드` @fern *기울임* OPN-1"), &names);
        let (highlights, code) = styles(&got, gpui::black());
        let mut last = 0;
        for (range, _) in &highlights {
            assert!(range.start >= last && got.text.is_char_boundary(range.start) && got.text.is_char_boundary(range.end));
            last = range.end;
        }
        assert_eq!(code.iter().map(|range| &got.text[range.clone()]).collect::<Vec<_>>(), ["코드"]);
        assert!(highlights.iter().any(|(range, style)| &got.text[range.clone()] == "굵게" && style.font_weight == Some(FontWeight::SEMIBOLD)));
        assert!(highlights.iter().any(|(range, style)| &got.text[range.clone()] == "@fern" && style.color == Some(brand::fox_orange())));
    }

    #[test]
    fn a_selection_across_formatted_lines_copies_the_words() {
        // Each block is one piece; a drag across them copies their rendered text, a line each.
        let (known, bot, is_task) = fixture();
        let names = names_for(&known, &bot, &is_task);
        let blocks = markdown::parse_chat("# Plan\n\n- ship **OPN-1**\n- ask @fern\n\nSee https://x.dev");
        fn pieces(blocks: &[Block], names: &Names, out: &mut Vec<String>) {
            for block in blocks {
                match block {
                    Block::Heading(_, spans) | Block::Paragraph(spans) => out.push(inline(spans, names).text),
                    Block::List { items, .. } => items.iter().for_each(|item| pieces(item, names, out)),
                    Block::Quote(inner) => pieces(inner, names, out),
                    _ => {},
                }
            }
        }
        let mut texts = Vec::new();
        pieces(&blocks, &names, &mut texts);
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        assert_eq!(texts, ["Plan", "ship OPN-1", "ask @fern", "See https://x.dev"]);
        assert_eq!(copied_text(&texts, (0, 1), (3, 3)), "lan\nship OPN-1\nask @fern\nSee");
    }
}
