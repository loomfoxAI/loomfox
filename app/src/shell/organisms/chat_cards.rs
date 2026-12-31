//! Approvals filed to a channel, as cards in its stream (the Chat elements board's Hire
//! proposal, Approval, New hire joined, Connector needed and Connector added): under the bot
//! that asked, at the time it asked, with the decision in place. A hire's Details opens beside the stream (the hire-proposal board).
//! The approvals themselves live in [`loomfox_core::approval`]; nothing here decides one except
//! through [`Shell::decide`].

use gpui::{AnyElement, Context, FontWeight, Hsla, SharedString, div, prelude::*, px};
use std::collections::{HashMap, HashSet};

use loomfox_core::approval::{Approval, Kind, Status};
use loomfox_core::channel::{COMPANY_LIBRARY, Post, SkillChange, merge_skill_changes};

use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::fox_avatar;
use crate::shell::molecules::task_state::glyph_badge;
use crate::shell::pages::onboarding::{chalk_button, probed};
use crate::shell::templates::companies::{Page, dollars};
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// The widest a card in a post runs, as on the board.
const CARD_WIDTH: f32 = 560.0;

/// What an approval adds to a channel's stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum StreamCard {
    /// The ask itself, under whoever asked, at the time they asked.
    Ask(u32),
    /// A hire or a connector from the channel was approved: Loomfox says the bot joined, or
    /// the connector is connected, at the time you approved.
    Granted(u32),
    /// A run this channel woke ended: its summary, or what failed.
    RunEnded(u32),
}

/// The cards `approvals` filed to `channel` add to its stream, oldest first, each with its time
/// (Unix seconds).
pub(in crate::shell) fn stream_cards(approvals: &[Approval], runs: &[crate::data::ChannelRun], channel: &str) -> Vec<(u64, StreamCard)> {
    let mut cards: Vec<(u64, StreamCard)> = Vec::new();
    for item in approvals.iter().filter(|item| item.channel.as_deref().map(|name| name.trim_start_matches('#')) == Some(channel)) {
        let asked = loomfox_core::time::parse_rfc3339(&item.created).unwrap_or(0);
        cards.push((asked, StreamCard::Ask(item.n)));
        // Never above its own ask, even with a clock that disagrees.
        if matches!(item.kind, Kind::Hire | Kind::Connector)
            && item.status == Status::Approved
            && let Some(at) = item.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339)
        {
            cards.push((at.max(asked), StreamCard::Granted(item.n)));
        }
    }
    cards.extend(runs.iter().filter(|run| run.channel == channel).map(|run| (run.ended, StreamCard::RunEnded(run.n))));
    cards.sort_by_key(|(at, card)| (*at, !matches!(card, StreamCard::Ask(_))));
    cards
}

/// A decided (or put-aside) approval's outcome as a task-state shape and word; None while it
/// waits on you, when its buttons say what to do.
pub(in crate::shell) fn outcome(item: &Approval, now: u64) -> Option<(Glyph, &'static str)> {
    match item.status {
        _ if item.waiting(now) => None,
        Status::Approved if item.kind == Kind::Hire => Some((Glyph::Done, "Hired")),
        Status::Approved if item.kind == Kind::Connector => Some((Glyph::Done, "Connected")),
        Status::Approved => Some((Glyph::Done, "Approved")),
        Status::Declined => Some((Glyph::Idle, "Declined")),
        Status::ChangesRequested => Some((Glyph::WaitingOn, "Sent back")),
        Status::Snoozed => Some((Glyph::Paused, "Not now")),
        Status::Pending => None,
    }
}

/// The line under a proposed hire: "reports to Wren · Claude Code · $30/mo budget", with only
/// what is known.
pub(in crate::shell) fn hire_line(reports_to: Option<&str>, agent: Option<&str>, budget_usd: Option<f64>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(boss) = reports_to {
        parts.push(format!("reports to {boss}"));
    }
    if let Some(agent) = agent.filter(|agent| !agent.is_empty()) {
        parts.push(agent.to_string());
    }
    if let Some(usd) = budget_usd {
        parts.push(format!("{}/mo budget", dollars(usd)));
    }
    parts.join(" · ")
}

/// The skill changes recorded in a channel's posts ([`loomfox_core::channel::skills_changed`]),
/// one card per run: the post each card stands in for (the run's first change, by id) with the
/// run's changes merged, and the ids of the run's other changes, which show nothing. Changes
/// recorded without a run go together while nothing else is posted between them.
pub(in crate::shell) fn skill_groups(posts: &[Post]) -> (HashMap<String, Vec<SkillChange>>, HashSet<String>) {
    let mut leaders: Vec<(String, Vec<&SkillChange>)> = Vec::new();
    let mut folded: HashSet<String> = HashSet::new();
    // The open group of each run, and the last post's group for changes without a run.
    let mut by_run: HashMap<(String, u32), usize> = HashMap::new();
    let mut last: Option<(String, usize)> = None;
    for post in posts.iter().filter(|post| post.in_channel()) {
        let Some(change) = &post.skills else {
            last = None;
            continue;
        };
        let open = match post.run {
            Some(run) => by_run.get(&(post.by.clone(), run)).copied(),
            None => last.as_ref().filter(|(by, _)| *by == post.by).map(|(_, ix)| *ix),
        };
        match open {
            Some(ix) => {
                leaders[ix].1.push(change);
                folded.insert(post.id.clone());
            },
            None => {
                leaders.push((post.id.clone(), vec![change]));
                let ix = leaders.len() - 1;
                if let Some(run) = post.run {
                    by_run.insert((post.by.clone(), run), ix);
                }
                last = Some((post.by.clone(), ix));
            },
        }
        if post.run.is_some() {
            last = None;
        }
    }
    let groups = leaders.into_iter().map(|(id, changes)| (id, merge_skill_changes(changes))).collect();
    (groups, folded)
}

/// A card's title for a run's skill changes: "Skills added · 5 bots · 26 skills".
pub(in crate::shell) fn skills_title(changes: &[SkillChange]) -> String {
    let added = changes.iter().any(|change| !change.added.is_empty());
    let removed = changes.iter().any(|change| !change.removed.is_empty());
    let what = match (added, removed) {
        (true, false) => "Skills added",
        (false, true) => "Skills removed",
        _ => "Skills changed",
    };
    let bots = changes.iter().filter(|change| change.to != COMPANY_LIBRARY).count();
    let skills: usize = changes.iter().map(|change| change.added.len() + change.removed.len()).sum();
    let mut parts = vec![what.to_string()];
    if bots > 0 {
        parts.push(crate::shell::templates::companies::plural(bots, "bot", "bots"));
    }
    parts.push(crate::shell::templates::companies::plural(skills, "skill", "skills"));
    parts.join(" · ")
}

/// Under a budget warning: "$48 of $60 · resets Jan 1" (budgets run by calendar month, so
/// the month after `month`, "2026-12").
pub(in crate::shell) fn budget_line(budget: loomfox_core::Budget, month: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let next = month.get(5..7).and_then(|m| m.parse::<usize>().ok()).map_or("next month", |m| MONTHS[m % 12]);
    format!(
        "{} of {} · resets {next} 1",
        dollars(budget.used as f64 / 100.0),
        dollars(budget.limit as f64 / 100.0)
    )
}

/// A run summary's line: "Run 3 · 14m · 41k tokens · $0.62", with only what was recorded.
pub(in crate::shell) fn run_line(run: &crate::data::ChannelRun) -> String {
    let mut parts = vec![format!("Run {}", run.n)];
    let secs = run.ended.saturating_sub(run.session.started);
    if run.session.started > 0 && secs > 0 {
        parts.push(if secs < 60 { format!("{secs}s") } else if secs < 3600 { format!("{}m", secs / 60) } else { format!("{}h {}m", secs / 3600, secs / 60 % 60) });
    }
    if let Some(tokens) = run.tokens.filter(|tokens| *tokens > 0) {
        parts.push(if tokens >= 1000 { format!("{}k tokens", (tokens + 500) / 1000) } else { format!("{tokens} tokens") });
    }
    if let Some(usd) = run.usd {
        parts.push(dollars(usd));
    }
    parts.join(" · ")
}

/// [`run_line`] under one answer of a run that answered many times: "Run 7 total · 10h 39m · …",
/// so its whole time, tokens and cost don't read as the answer's (the line over the answer has
/// that turn's own time).
pub(in crate::shell) fn run_total_line(run: &crate::data::ChannelRun) -> String {
    let line = run_line(run);
    let head = format!("Run {}", run.n);
    match line.strip_prefix(&head) {
        Some(rest) if !rest.is_empty() => format!("{head} total{rest}"),
        _ => line,
    }
}

/// A connectors list entry's name ("Notion"), else its id.
fn connector_name(id: &str) -> String {
    loomfox_core::worker::entry(id).map(|entry| entry.name.clone()).unwrap_or_else(|| id.to_string())
}

/// An access level in words, as the bot's Connectors tab offers them.
pub(in crate::shell) fn access_words(level: &str) -> &'static str {
    match level {
        "read" => "read only",
        "ask" => "asks before changing",
        _ => "read and write",
    }
}

/// The first paragraph of a soul.md that says something (headings left out).
pub(in crate::shell) fn soul_gist(soul: &str) -> Option<String> {
    soul.split("\n\n")
        .map(|block| block.lines().filter(|line| !line.trim_start().starts_with('#')).collect::<Vec<_>>().join(" "))
        .map(|block| block.trim().to_string())
        .find(|block| !block.is_empty())
}

impl Shell {
    /// Who a bot reports to, by name ("you" for you).
    fn boss_name(&self, company: &CompanyView, id: &str) -> Option<String> {
        if id.is_empty() {
            return None;
        }
        if id == loomfox_core::fox::GOD {
            return Some("you".into());
        }
        Some(company.fox_name(id))
    }

    /// The agent a bot runs on, by name: its own, else the default one.
    fn runs_on(&self, fox: Option<&FoxView>) -> Option<String> {
        match fox.map(|fox| fox.agent.as_str()).filter(|agent| !agent.is_empty()) {
            Some(agent) => Some(self.agent_label(agent)),
            None => self.agents.default_agent().map(|spec| spec.name),
        }
    }

    /// The face and name over a card: the bot that asked (with AI), or what asked when no bot
    /// did ("Run #4 (no bot)").
    /// `shown`: the name `channel::posts` resolved for a post's author, used as it is.
    #[allow(clippy::too_many_arguments)]
    fn card_header(&self, company: &CompanyView, by: &str, shown: Option<&str>, at: u64, key: &str, theme: &Theme, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let you = by == loomfox_core::fox::GOD;
        let fox = company.profile(by);
        let name = if let Some(shown) = shown.filter(|_| !you) {
            shown.to_string()
        } else if you {
            self.user_label()
        } else {
            fox.map(|fox| fox.name.clone())
                .or_else(|| loomfox_core::approval::requester_words(by))
                .unwrap_or_else(|| by.to_string())
        };
        let face = if you { self.user_avatar(28.0, theme) } else { fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 28.0) };
        // The face and name open the bot's page; the card's body keeps its own click.
        let face = self.bot_link(format!("{key}-face"), by, crate::shell::molecules::foxes::LinkLook::Face, face, cx);
        let line = div()
            .flex()
            .items_baseline()
            .gap_2()
            .child(self.bot_link(format!("{key}-name"), by, crate::shell::molecules::foxes::LinkLook::Name, div().text_sm().font_weight(FontWeight::SEMIBOLD).child(name), cx))
            .when(fox.is_some(), |this| {
                this.child(div().text_xs().px_1().rounded_sm().border_1().border_color(theme.border).text_color(theme.muted_foreground).child("AI"))
            })
            .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(clock(at)))
            .into_any_element();
        (face, line)
    }

    /// A card's frame: one row, at most 560px; orange-edged while it waits on you.
    fn card_frame(&self, asks: bool, theme: &Theme) -> gpui::Div {
        div()
            .mt_2()
            .max_w(px(CARD_WIDTH))
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2p5()
            .rounded_lg()
            .border_1()
            .when(asks, |this| this.border_color(brand::fox_orange().opacity(0.45)).bg(attention_wash()))
            .when(!asks, |this| this.border_color(theme.border).bg(brand::panel_raised()))
    }

    /// An approval filed to the channel, as a post from the bot that asked. A hire shows the
    /// bot proposed (reports to, agent, budget) with Details and Hire; anything else its title
    /// and summary with Preview (its approval page) and Approve. Once decided, the outcome.
    pub(in crate::shell) fn approval_post(&self, company: &CompanyView, item: &Approval, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let at = loomfox_core::time::parse_rfc3339(&item.created).unwrap_or(0);
        let (face, header) = self.card_header(company, &item.requested_by, None, at, &format!("ch-ask-{}", item.n), theme, cx);
        let card = self.approval_card(company, item, now, theme, cx);
        probed(
            format!("ch-approval-{}", item.n),
            div().flex().items_start().gap_3().px_2().py_1().child(face).child(div().flex_1().min_w_0().child(header).child(card)),
        )
    }

    /// The card of [`approval_post`](Self::approval_post) by itself: under a bot's own row,
    /// whose face and name are already there.
    pub(in crate::shell) fn approval_card(&self, company: &CompanyView, item: &Approval, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let n = item.n;
        let done = outcome(item, now);
        let asks = done.is_none();
        match (&item.kind, &item.hire) {
            (Kind::Hire, Some(hire)) => {
                let fox = company.profile(&hire.fox);
                let boss = self.boss_name(company, &hire.reports_to);
                let role = (!hire.role.is_empty()).then(|| hire.role.to_lowercase());
                let title = match role {
                    Some(role) => format!("{} · {role}", hire.name),
                    None => hire.name.clone(),
                };
                let line = hire_line(boss.as_deref(), self.runs_on(fox).as_deref(), hire.budget_usd.or_else(|| fox.and_then(crate::shell::templates::companies::limit_usd)));
                let details = probed(
                    format!("ch-hire-details-{n}"),
                    Button::new(("ch-hire-details", n as usize), "Details")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .rounded_full()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.ch.proposal = Some(n);
                            this.ch.task_draft = None;
                            cx.notify();
                        })),
                );
                let hire_button = asks.then(|| {
                    probed(
                        format!("ch-hire-{n}"),
                        chalk_button(("ch-hire", n as usize), format!("Hire {}", hire.name), cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.decide(n, Status::Approved, None, cx);
                        })),
                    )
                });
                self.card_frame(asks, theme)
                    .id(SharedString::from(format!("ch-hire-card-{n}")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ch.proposal = Some(n);
                            this.ch.task_draft = None;
                        cx.notify();
                    }))
                    .child(fox_avatar(&hire.name, fox.and_then(|fox| fox.portrait.as_ref()), 34.0))
                    .child(two_lines(title, line, theme))
                    .children(done.map(|(glyph, word)| glyph_badge(glyph, word, format!("ch-approval-{n}"), theme, cx)))
                    .child(details)
                    .children(hire_button)
                    .into_any_element()
            },
            (Kind::Connector, _) if item.connector.is_some() => {
                let ask = item.connector.clone().unwrap_or_default();
                let name = connector_name(&ask.id);
                let fox = company.profile(&ask.fox).map(|fox| fox.name.clone()).unwrap_or_else(|| ask.fox.clone());
                let line = format!("for {fox} · {}", access_words(&ask.access));
                let not_now = asks.then(|| {
                    probed(
                        format!("ch-connector-later-{n}"),
                        Button::new(("ch-connector-later", n as usize), "Not now")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .rounded_full()
                            .on_click(cx.listener(move |this, _, _, cx| this.snooze_approval(n, cx))),
                    )
                });
                let connect = asks.then(|| {
                    probed(
                        format!("ch-connector-connect-{n}"),
                        chalk_button(("ch-connector-connect", n as usize), "Connect", cx.listener(move |this, _, _, cx| this.decide(n, Status::Approved, None, cx))),
                    )
                });
                self.card_frame(asks, theme)
                    .child(crate::shell::atoms::logos::connector_mark(&ask.id, &name, 34.0))
                    .child(two_lines(format!("Connect {name}"), line, theme))
                    .children(done.map(|(glyph, word)| glyph_badge(glyph, word, format!("ch-approval-{n}"), theme, cx)))
                    .children(not_now)
                    .children(connect)
                    .into_any_element()
            },
            _ => {
                let line = item.summary.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or(item.kind.as_str()).to_string();
                // The same buttons as its Needs you row: a command a card can't show whole is read
                // on its page first (Allow here would only be refused), a git or macOS block is
                // fixed there, and a plain command is allowed once.
                let command = loomfox_core::approval::command::is_command(item);
                // Allowed here only when the card shows the whole call (wrapped, never cut).
                let whole = card_command(item);
                // Or read on it, with Details open: a call a few lines long (an MCP call's input, an edit).
                let inline = command && card_whole(item);
                let read_first = command && whole.is_none() && !inline;
                let (open, approve_word): (SharedString, SharedString) = if command {
                    ("Details".into(), t!("needs.allow_once").into_owned().into())
                } else if crate::shell::pages::access_blockers::blocker_ask(item).is_some() {
                    ("Details".into(), t!("needs.fix").into_owned().into())
                } else if item.kind == Kind::Access {
                    ("Details".into(), t!("ch.allow").into_owned().into())
                } else {
                    ("Preview".into(), "Approve".into())
                };
                // A command request is answered right on its card: Allow once, its Always allow and
                // Deny, with Details opening the whole call in place. Only one a card can't vouch
                // for (long, elsewhere, more than its command) goes to its page first.
                let open_here = command && asks && !read_first;
                let details_open = open_here && self.ch.card_details == Some(n);
                let preview = (!(asks && read_first)).then(|| {
                    let open_word: SharedString = if details_open { t!("ch.hide_details").into_owned().into() } else { open };
                    probed(
                        format!("ch-approval-preview-{n}"),
                        Button::new(("ch-approval-preview", n as usize), open_word)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .rounded_full()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if open_here {
                                    this.ch.card_details = if this.ch.card_details == Some(n) { None } else { Some(n) };
                                    cx.notify();
                                } else {
                                    this.open_approval_from_chat(n, cx);
                                }
                            })),
                    )
                });
                let review = (asks && read_first).then(|| {
                    probed(
                        format!("ch-approval-review-{n}"),
                        chalk_button(("ch-approval-review", n as usize), t!("needs.read_first").into_owned(), cx.listener(move |this, _, _, cx| {
                            this.open_approval_from_chat(n, cx);
                            this.open_approval_detail(n, cx);
                        })),
                    )
                });
                let deny = (command && asks).then(|| {
                    probed(
                        format!("ch-approval-deny-{n}"),
                        Button::new(("ch-approval-deny", n as usize), t!("needs.deny").into_owned())
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Sm)
                            .rounded_full()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.decide(n, Status::Declined, None, cx);
                            })),
                    )
                });
                let approve = (asks && !read_first).then(|| {
                    probed(
                        format!("ch-approval-approve-{n}"),
                        chalk_button(("ch-approval-approve", n as usize), approve_word, cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.allow_from_card(n, cx);
                        })),
                    )
                });
                // Its Always allow: every call like it from now on, so a long one needs no reading
                // first.
                let company_path = company.path.clone();
                let always = crate::shell::templates::companies::always_label_read(item, details_open && card_whole(item)).filter(|_| asks).map(|label| {
                    probed(
                        format!("ch-approval-always-{n}"),
                        Button::new(("ch-approval-always", n as usize), label)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .rounded_full()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.always_allow_connector(company_path.clone(), n, cx);
                            })),
                    )
                });
                let ask = crate::shell::pages::approval_detail::command_ask(item);
                // What a connector's Always allow reaches, beside it.
                let reaches = crate::shell::templates::companies::always_reaches(item, details_open && card_whole(item)).filter(|_| asks).map(|reaches| {
                    probed(format!("ch-approval-reaches-{n}"), div().text_xs().text_color(theme.muted_foreground).whitespace_normal().child(reaches))
                });
                // Details, in place: the whole call and where it runs.
                let details = ask.filter(|_| details_open).map(|ask| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(probed(format!("ch-approval-whole-{n}"), div().w_full().min_w_0().whitespace_normal().text_color(theme.foreground).child(loomfox_core::visible::escaped(&ask.target))))
                        .when(!ask.cwd.is_empty(), |this| this.child(t!("ch.runs_in", folder = loomfox_core::visible::escaped(&ask.cwd)).into_owned()))
                });
                // A command shows whole and wrapped above its Allow: what you allow is what you read.
                let lines = match whole.filter(|_| asks) {
                    Some(target) => {
                        let who = company.profile(&item.requested_by).map(|fox| fox.name.clone()).unwrap_or_else(|| item.requested_by.clone());
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("ch.wants_to_run", name = who).into_owned()))
                            .child(probed(format!("ch-approval-command-{n}"), div().w_full().min_w_0().text_xs().whitespace_normal().child(target)))
                            .into_any_element()
                    },
                    None => two_lines(item.title.clone(), line, theme),
                };
                let buttons = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .children(preview)
                    .children(review)
                    .children(deny)
                    .children(always)
                    .children(approve);
                let frame = self.card_frame(asks, theme);
                if command && asks {
                    // A command's buttons go under it in the card, with what Details opens between.
                    frame.flex_col().items_start().gap(px(8.0)).child(lines).children(details).child(buttons).children(reaches).into_any_element()
                } else {
                    frame.child(lines).children(done.map(|(glyph, word)| glyph_badge(glyph, word, format!("ch-approval-{n}"), theme, cx))).child(buttons).into_any_element()
                }
            },
        }
    }

    /// An approval from the channel that gave something: the bot joined, or the connector is
    /// connected.
    pub(in crate::shell) fn granted_post(&self, company: &CompanyView, item: &Approval, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = item.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339).unwrap_or(0).max(loomfox_core::time::parse_rfc3339(&item.created).unwrap_or(0));
        let card = match item.kind {
            Kind::Hire => self.joined_card(company, item, theme, cx)?,
            Kind::Connector => self.connected_card(company, item, theme, cx)?,
            _ => return None,
        };
        Some(probed(
            format!("ch-granted-{}", item.n),
            div()
                .pl(px(40.0))
                .child(loomfox_line(at, theme))
                .child(card),
        ))
    }

    /// A connector you gave: "Notion connected", by you, to whom and at what access, with
    /// Permissions (the bot's Connectors tab).
    fn connected_card(&self, company: &CompanyView, item: &Approval, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = item.connector.as_ref()?;
        let n = item.n;
        let name = connector_name(&ask.id);
        let fox = company.profile(&ask.fox).map(|fox| fox.name.clone()).unwrap_or_else(|| ask.fox.clone());
        let id = ask.fox.clone();
        Some(
            self.card_frame(false, theme)
                .child(crate::shell::atoms::logos::connector_mark(&ask.id, &name, 34.0))
                .child(two_lines(format!("{name} connected"), format!("by you · {fox}, {}", access_words(&ask.access)), theme))
                .child(probed(
                    format!("ch-connected-permissions-{n}"),
                    Button::new(("ch-connected-permissions", n as usize), "Permissions")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .rounded_full()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.go(Page::Worker(id.clone()), cx);
                            this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Connectors;
                            cx.notify();
                        })),
                ))
                .into_any_element(),
        )
    }

    /// A hire from the channel, approved: the bot joined (role, skills, who it reports to), with
    /// Profile (its page) and Say hi (@name in the box).
    fn joined_card(&self, company: &CompanyView, item: &Approval, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hire = item.hire.as_ref()?;
        let n = item.n;
        let fox = company.profile(&hire.fox);
        let name = fox.map(|fox| fox.name.clone()).unwrap_or_else(|| hire.name.clone());
        let skills = fox.map(|fox| fox.skills.len()).unwrap_or(hire.skills.len());
        let mut parts: Vec<String> = Vec::new();
        if !hire.role.is_empty() {
            parts.push(hire.role.to_lowercase());
        }
        parts.push(crate::shell::templates::companies::plural(skills, "skill", "skills"));
        parts.extend(self.boss_name(company, fox.map(|fox| fox.reports_to.as_str()).unwrap_or(&hire.reports_to)).map(|boss| format!("reports to {boss}")));
        let id = hire.fox.clone();
        let mention = format!("@{} ", name.split_whitespace().next().unwrap_or(&name));
        let card = self
            .card_frame(false, theme)
            .child(fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 34.0))
            .child(two_lines(format!("{name} joined the team"), parts.join(" · "), theme))
            .child(probed(
                format!("ch-joined-profile-{n}"),
                Button::new(("ch-joined-profile", n as usize), "Profile")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Worker(id.clone()), cx))),
            ))
            .child(probed(
                format!("ch-joined-hi-{n}"),
                Button::new(("ch-joined-hi", n as usize), "Say hi")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let composer = this.ch.composer.clone();
                        composer.update(cx, |input, cx| input.prefill(&mention, cx));
                        let handle = gpui::Focusable::focus_handle(composer.read(cx), cx);
                        window.focus(&handle, cx);
                        cx.notify();
                    })),
            ));
        Some(card.into_any_element())
    }

    /// A run's skill changes as one card, under whoever made them (the bot whose run it was, or
    /// Loomfox for yours): a row per bot (face, name, the skills as chips, how many), then the
    /// company library's size, the first bot's Skills and the company library. Rows open the
    /// bot's Skills tab.
    pub(in crate::shell) fn skills_post(&self, company: &CompanyView, post: &Post, changes: &[SkillChange], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let at = loomfox_core::time::parse_rfc3339(&post.ts).unwrap_or(0);
        let key = post.id.clone();
        let chip = |text: String, gone: bool| {
            div()
                .flex_none()
                .px(px(7.0))
                .py(px(1.0))
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .text_xs()
                .text_color(if gone { theme.muted_foreground } else { theme.foreground })
                .when(gone, |this| this.line_through())
                .child(text)
        };
        let rows: Vec<AnyElement> = changes
            .iter()
            .enumerate()
            .map(|(ix, change)| {
                let library = change.to == COMPANY_LIBRARY;
                let fox = (!library).then(|| company.profile(&change.to)).flatten();
                let name = if library { "Company".to_string() } else { fox.map(|fox| fox.name.clone()).unwrap_or_else(|| change.to.clone()) };
                let face = if library {
                    div()
                        .flex_none()
                        .size(px(22.0))
                        .rounded_md()
                        .border_1()
                        .border_color(brand::fox_orange().opacity(0.6))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(9.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(brand::apricot())
                        .child(initials(&company.name))
                        .into_any_element()
                } else {
                    fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 22.0).into_any_element()
                };
                let all: Vec<(String, bool)> = change
                    .added
                    .iter()
                    .map(|skill| (skill.clone(), false))
                    .chain(change.removed.iter().map(|skill| (skill.clone(), true)))
                    .collect();
                let shown = all.len().min(3);
                let more = all.len() - shown;
                let to = change.to.clone();
                probed(
                    format!("ch-skills-row-{ix}"),
                    div()
                        .id(SharedString::from(format!("ch-skills-{key}-{ix}")))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py(px(7.0))
                        .text_sm()
                        .when(ix > 0, |this| this.border_t_1().border_color(theme.border))
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_skills_of(&to, cx)))
                        .child(face)
                        .child(div().flex_none().w(px(72.0)).font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().overflow_hidden().text_ellipsis().child(name))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .gap_1()
                                .overflow_hidden()
                                .children(all.into_iter().take(shown).map(|(skill, gone)| chip(skill, gone)))
                                .when(more > 0, |this| this.child(chip(format!("+{more}"), false).text_color(theme.muted_foreground))),
                        )
                        .child(div().flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child((change.added.len() + change.removed.len()).to_string())),
                )
            })
            .collect();
        let library = company.skills.iter().filter(|skill| skill.level == loomfox_core::Level::Company).count();
        let first = changes.iter().find(|change| change.to != COMPANY_LIBRARY).map(|change| change.to.clone());
        let first_name = first.as_deref().map(|id| company.fox_name(id));
        let card = div()
            .mt_2()
            .max_w(px(CARD_WIDTH))
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().flex_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(skills_title(changes)))
                    .child(glyph_badge(Glyph::Done, "Done", format!("ch-skills-done-{key}"), theme, cx)),
            )
            .children(rows)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1().text_xs().text_color(theme.muted_foreground).child(format!(
                        "{} in the company library",
                        crate::shell::templates::companies::plural(library, "skill", "skills")
                    )))
                    .children(first.zip(first_name).map(|(id, name)| {
                        probed(
                            "ch-skills-open",
                            Button::new(SharedString::from(format!("ch-skills-open-{key}")), format!("Open {name}’s Skills"))
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Sm)
                                .rounded_full()
                                .on_click(cx.listener(move |this, _, _, cx| this.open_skills_of(&id, cx))),
                        )
                    }))
                    .child(probed(
                        "ch-skills-library",
                        Button::new(SharedString::from(format!("ch-skills-library-{key}")), "Company library")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .rounded_full()
                            .on_click(cx.listener(|this, _, _, cx| this.go(Page::Skills, cx))),
                    )),
            );
        if post.by == loomfox_core::channel::LOOMFOX {
            return div()
                .pl(px(40.0))
                .child(loomfox_line(at, theme))
                .child(card)
                .into_any_element();
        }
        let (face, header) = self.card_header(company, &post.by, Some(&post.by_name), at, &format!("ch-skills-{}", post.id), theme, cx);
        div().flex().items_start().gap_3().px_2().py_1().child(face).child(div().flex_1().min_w_0().child(header).child(card)).into_any_element()
    }

    /// Loomfox's warning in a bot's DM once it passed its budget's alert this month (the Chat
    /// elements board's Budget warning): "Wren is at 80% of this month's budget", spent of the
    /// limit and when it resets (the 1st), with Raise budget (the bot's Budget tab). None
    /// without a budget or an alert this month.
    pub(in crate::shell) fn budget_post(&self, fox: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (at, budget) = (fox.budget_alert?, fox.budget.filter(|budget| budget.limit > 0)?);
        let id = fox.id.clone();
        let mark = div()
            .flex_none()
            .size(px(16.0))
            .rounded_full()
            .bg(brand::failed())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.0))
            .font_weight(FontWeight::BOLD)
            .text_color(brand::ink())
            .child("$");
        let card = self
            .card_frame(false, theme)
            .child(mark)
            .child(two_lines(
                format!("{} is at {}% of this month’s budget", fox.name, budget.percent()),
                budget_line(budget, &loomfox_core::usage::this_month()),
                theme,
            ))
            .child(probed(
                "dm-budget-raise",
                Button::new("dm-budget-raise", "Raise budget")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.go(Page::Worker(id.clone()), cx);
                        this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Budget;
                        cx.notify();
                    })),
            ));
        Some(probed("dm-budget", div().child(loomfox_line(at, theme)).child(card)))
    }

    /// A run the channel woke, ended, under its bot at the time it ended (the Chat elements
    /// board's Run summary, and Failed when it failed): Done with "Run 3 · 14m · 41k tokens ·
    /// $0.62", or "Run 3 failed · exit 1" with what it was last doing. The card opens the run on
    /// the bot's page (Open log on a failed one). Only what its session and usage recorded.
    pub(in crate::shell) fn run_post(&self, company: &CompanyView, run: &crate::data::ChannelRun, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let n = run.n;
        let by = run.fox.clone().unwrap_or_default();
        let (face, header) = self.card_header(company, &by, None, run.ended, &format!("ch-run-{}", run.n), theme, cx);
        let open = {
            let (fox, file) = (by.clone(), run.session.file.clone());
            move |this: &mut Shell, cx: &mut Context<Shell>| {
                this.go(Page::Worker(fox.clone()), cx);
                this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Runs;
                this.co.bot.run = Some(file.clone());
                cx.notify();
            }
        };
        let card = if run.failed() {
            let outcome = run.session.outcome();
            let title = match outcome.strip_prefix("failed (").and_then(|rest| rest.strip_suffix(')')) {
                Some(exit) => format!("Run {n} failed · {exit}"),
                None => format!("Run {n} failed"),
            };
            let line = crate::shell::molecules::task_state::run_said(&run.session).unwrap_or_else(|| run_line(run));
            let mark = div()
                .flex_none()
                .size(px(16.0))
                .rounded_full()
                .bg(brand::failed())
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.0))
                .font_weight(FontWeight::BOLD)
                .text_color(brand::ink())
                .child("×");
            self.card_frame(false, theme)
                .border_color(brand::failed().opacity(0.45))
                .child(mark)
                .child(two_lines(title, line, theme))
                .child(probed(
                    format!("ch-run-log-{n}"),
                    Button::new(("ch-run-log", n as usize), "Open log")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .rounded_full()
                        .on_click(cx.listener(move |this, _, _, cx| open(this, cx))),
                ))
                .into_any_element()
        } else {
            // The word the bot page's Runs tab gives it.
            let (glyph, word) = crate::shell::molecules::task_state::run_outcome(&run.session);
            let card = self
                .card_frame(false, theme)
                .id(SharedString::from(format!("ch-run-card-{n}")))
                .cursor_pointer()
                .hover(|this| this.bg(theme.accent))
                .on_click(cx.listener(move |this, _, _, cx| open(this, cx)))
                .child(glyph_badge(glyph, word, format!("ch-run-{n}"), theme, cx))
                .child(div().flex_1().min_w_0().text_sm().child(run_line(run)));
            probed(format!("ch-run-card-{n}"), card)
        };
        // What it did, folded (failed work stays open), above how it ended.
        let key = format!("ch-trace-run-{n}");
        let dispatch = company.home.dispatches.iter().find(|dispatch| dispatch.n == n);
        let trace = dispatch.map(crate::shell::organisms::run_trace::trace_of).unwrap_or_default();
        let shown = dispatch.and_then(|dispatch| self.trace_view(company, dispatch, &trace, &key, theme, cx));
        let header = div().flex().items_baseline().gap_2().child(header).children(self.context_pill(&trace, &key, theme));
        probed(
            format!("ch-run-{n}"),
            div().flex().items_start().gap_3().px_2().py_1().child(face).child(div().flex_1().min_w_0().child(header).children(shown).child(card)),
        )
    }

    /// A bot's Skills tab, or Companies › Skills for the company library.
    fn open_skills_of(&mut self, to: &str, cx: &mut Context<Self>) {
        if to == COMPANY_LIBRARY {
            self.go(Page::Skills, cx);
            return;
        }
        self.go(Page::Worker(to.to_string()), cx);
        self.co.worker_tab = crate::shell::pages::bot_page::BotTab::Memory;
        cx.notify();
    }

    /// Puts approval `n` aside until this time tomorrow (Not now); it comes back by itself.
    pub(in crate::shell) fn snooze_approval(&mut self, n: u32, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let until = loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(loomfox_core::time::now_secs() + 86_400));
        let result = loomfox_core::approval::get(&company, &n.to_string()).and_then(|item| loomfox_core::approval::snooze(&item, &until));
        self.co.error = result.err();
        self.ch.proposal = None;
        self.reload(cx);
        cx.notify();
    }

    /// A hire proposal's Details beside the stream (in place of the channel's side panel): who, why the bot that asked suggests it,
    /// who it reports to, what it runs on and its budget, its soul.md, skills and connectors,
    /// then Not now and Hire. Only what the proposal and the pending bot's folder hold.
    pub(in crate::shell) fn proposal_panel(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self.ch.proposal?;
        let item = company.home.approvals.iter().find(|item| item.n == n)?;
        let hire = item.hire.as_ref()?;
        let fox = company.profile(&hire.fox);
        let now = loomfox_core::time::now_secs();
        let asks = outcome(item, now).is_none();
        let asker = company
            .profile(&item.requested_by)
            .map(|fox| fox.name.clone())
            .or_else(|| loomfox_core::approval::requester_words(&item.requested_by))
            .unwrap_or_else(|| item.requested_by.clone());
        // A row of the key/value list: the key muted, the value beside it.
        let key_row = |key: &'static str, value: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(div().flex_none().w(px(96.0)).text_color(theme.muted_foreground).child(key))
                .child(div().flex_1().min_w_0().flex().items_center().gap_1p5().child(value))
                .into_any_element()
        };
        let group = || div().flex().flex_col().gap_1p5().pt_3().border_t_1().border_color(theme.border);
        // Role: reports to, runs on, budget.
        let mut role: Vec<AnyElement> = Vec::new();
        let boss_id = fox.map(|fox| fox.reports_to.clone()).filter(|id| !id.is_empty()).unwrap_or_else(|| hire.reports_to.clone());
        if let Some(boss) = self.boss_name(company, &boss_id) {
            let face = company.profile(&boss_id).map(|boss| fox_avatar(&boss.name, boss.portrait.as_ref(), 18.0));
            role.push(key_row("Reports to", div().flex().items_center().gap_1p5().children(face).child(boss).into_any_element()));
        }
        if let Some(agent) = self.runs_on(fox) {
            role.push(key_row("Runs on", div().child(agent).into_any_element()));
        }
        if let Some(usd) = hire.budget_usd.or_else(|| fox.and_then(crate::shell::templates::companies::limit_usd)) {
            role.push(key_row("Budget", div().child(format!("{} a month", dollars(usd))).into_any_element()));
        }
        // soul.md: its gist, and Open soul.md (shown in its folder).
        let soul_path: Option<std::path::PathBuf> = fox.map(|fox| fox.path.join("SOUL.md")).filter(|path| path.is_file());
        let soul = soul_path.as_ref().and_then(|path| std::fs::read_to_string(path).ok()).and_then(|text| soul_gist(&text));
        let skills: Vec<String> = if hire.skills.is_empty() {
            fox.map(|fox| fox.skills.iter().map(|(name, _)| name.clone()).collect()).unwrap_or_default()
        } else {
            hire.skills.clone()
        };
        let connectors: Vec<String> = if hire.connectors.is_empty() { fox.map(|fox| fox.connectors.clone()).unwrap_or_default() } else { hire.connectors.clone() };
        let chip = |text: String| {
            div().px_2().py_0p5().rounded_md().border_1().border_color(theme.border).bg(brand::panel_raised()).text_xs().child(text)
        };
        let name = hire.name.clone();
        let subtitle = match hire.role.trim() {
            "" => format!("Proposed by {asker}"),
            role => format!("{role} · proposed by {asker}"),
        };
        let panel = div()
            .id("ch-proposal")
            .flex_none()
            .h_full()
            .w(px(440.0))
            .flex()
            .flex_col()
            .gap_3p5()
            .px(px(18.0))
            .py_4()
            .bg(brand::panel())
            .border_l_1()
            .border_color(theme.border)
            .shadow_lg()
            // The bot, and close.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 52.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(name.clone()))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(subtitle)),
                    )
                    .child(probed(
                        "ch-proposal-close",
                        div()
                            .id("ch-proposal-close")
                            .px_1()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|this| this.text_color(theme.foreground))
                            .child("×")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ch.proposal = None;
                                cx.notify();
                            })),
                    )),
            )
            // Why.
            .when(!hire.why.trim().is_empty(), |this| {
                this.child(
                    div()
                        .px_3()
                        .py_2p5()
                        .rounded_lg()
                        .border_1()
                        .border_color(brand::fox_orange().opacity(0.35))
                        .bg(attention_wash())
                        .text_sm()
                        .line_height(px(20.0))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(brand::apricot()).child(format!("Why {asker} suggests this")))
                        .child(hire.why.trim().to_string()),
                )
            })
            .when(!role.is_empty(), |this| this.child(group().children(role)))
            .when_some(soul.zip(soul_path), |this, (soul, path)| {
                this.child(
                    group().child(div().text_sm().italic().line_height(px(20.0)).child(soul)).child(probed(
                        "ch-proposal-soul",
                        div()
                            .id("ch-proposal-soul")
                            .text_xs()
                            .text_color(brand::apricot())
                            .cursor_pointer()
                            .hover(|this| this.underline())
                            .child("Open soul.md")
                            .on_click(move |_, _, _| crate::shell::organisms::projects::reveal(&path)),
                    )),
                )
            })
            .when(!skills.is_empty(), |this| this.child(group().child(div().flex().flex_wrap().gap_1p5().children(skills.into_iter().map(chip)))))
            .when(!connectors.is_empty(), |this| this.child(group().child(div().flex().flex_wrap().gap_1p5().children(connectors.into_iter().map(chip)))))
            // Not now, Hire.
            .child(
                div()
                    .mt_auto()
                    .pt_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_xs().text_color(theme.muted_foreground).child(format!("{name} can be paused or fired any time.")))
                    .when(asks, |this| {
                        this.child(probed(
                            "ch-proposal-later",
                            Button::new("ch-proposal-later", "Not now")
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Sm)
                                .rounded_full()
                                .on_click(cx.listener(move |this, _, _, cx| this.snooze_approval(n, cx))),
                        ))
                        .child(probed(
                            "ch-proposal-hire",
                            chalk_button("ch-proposal-hire", format!("Hire {name}"), cx.listener(move |this, _, _, cx| {
                                this.ch.proposal = None;
                                this.decide(n, Status::Approved, None, cx);
                            })),
                        ))
                    })
                    .when_some(outcome(item, now), |this, (glyph, word)| this.child(glyph_badge(glyph, word, "ch-proposal", theme, cx))),
            );
        Some(panel.into_any_element())
    }
}

/// A command request's whole call, as a channel card shows it next to Allow once: None when the
/// card can't show it whole (several lines, long, run elsewhere, extra fields: read on its page
/// first) or it isn't a command request.
pub(in crate::shell) fn card_command(item: &Approval) -> Option<String> {
    let ask = crate::shell::pages::approval_detail::command_ask(item)?;
    if crate::shell::templates::companies::command_to_read(item) {
        return None;
    }
    let shown = loomfox_core::approval::command::first_line(&ask.target);
    (shown == ask.target).then_some(shown)
}

/// The most a card's Details shows of a call, whole: more is read on its page.
const CARD_DETAILS_MAX: usize = 4000;
const CARD_DETAILS_LINES: usize = 60;

/// Whether a call other than a shell command (an MCP call, an edit) can be read whole on its
/// card, with Details open: one Loomfox checked, run in its own folder, asking for nothing
/// more, and short enough to show. A shell command a card can't show on its line is read on
/// its page.
pub(in crate::shell) fn card_whole(item: &Approval) -> bool {
    crate::shell::pages::approval_detail::command_ask(item).is_some_and(|ask| {
        ask.tool != "Bash"
            && !ask.hash.is_empty() && ask.cwd_usual && !crate::shell::templates::companies::asks_more(&ask.extra) && ask.target.len() <= CARD_DETAILS_MAX && ask.target.lines().count() <= CARD_DETAILS_LINES
    })
}

impl Shell {
    /// Allow once on a channel card: refused, with the reason under the stream, unless the card
    /// showed the whole call ([`card_command`]), checked again here, not only when drawing.
    pub(in crate::shell) fn allow_from_card(&mut self, n: u32, cx: &mut Context<Self>) {
        let shown = self.company_view().and_then(|company| company.home.approvals.iter().find(|item| item.n == n).cloned());
        if let Some(item) = shown.as_ref().filter(|item| loomfox_core::approval::command::is_command(item) && card_command(item).is_none()) {
            // One the card can show whole opens its Details first: you allow what you read.
            if card_whole(item) && self.ch.card_details != Some(n) {
                self.ch.card_details = Some(n);
                cx.notify();
                return;
            }
            if !card_whole(item) {
                self.co.error = Some(t!("needs.read_first_why").into_owned());
                cx.notify();
                return;
            }
        }
        self.decide(n, Status::Approved, None, cx);
    }

    /// Always allow for the connector request `n`'s MCP call goes to, from its row, toast or
    /// card: this call, and the bot's calls to that connector from now on.
    pub(in crate::shell) fn always_allow_connector(&mut self, company: std::path::PathBuf, n: u32, cx: &mut Context<Self>) {
        let offered = self
            .companies
            .iter()
            .find(|view| view.path == company)
            .and_then(|view| view.home.approvals.iter().find(|item| item.n == n))
            .is_some_and(|item| crate::shell::templates::companies::always_label_read(item, self.ch.card_details == Some(n) && card_whole(item)).is_some());
        if !offered {
            return;
        }
        self.co.nyd.always_here = true;
        self.decide_in(company, n, Status::Approved, None, cx);
        self.co.nyd.always_here = false;
    }
}

/// A card's title over its mono line.
fn two_lines(title: String, line: String, theme: &Theme) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(title))
        .when(!line.is_empty(), |this| this.child(div().text_xs().text_color(theme.muted_foreground).truncate().child(line)))
        .into_any_element()
}

/// The faint orange behind something that waits on you.
fn attention_wash() -> Hsla {
    brand::fox_orange().opacity(0.07)
}

/// "12:40" in your time zone.
fn clock(secs: u64) -> String {
    loomfox_core::time::local(secs).hm
}

/// A company's two letters, as on its badge in the rail: "Kitsune Studio" is KS.
fn initials(name: &str) -> String {
    let words: String = name.split_whitespace().filter_map(|word| word.chars().next()).take(2).collect();
    words.to_uppercase()
}

/// Loomfox's own line over a card it posts: a muted dot, "Loomfox · 09:41".
fn loomfox_line(at: u64, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(div().size(px(6.0)).rounded_full().bg(theme.muted_foreground))
        .child(format!("Loomfox · {}", clock(at)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(n: u32, channel: Option<&str>, kind: Kind, status: Status, created: &str, decided: Option<&str>) -> Approval {
        Approval {
            n,
            stem: format!("{n}-ask"),
            kind,
            title: "Ask".into(),
            summary: String::new(),
            on_approval: String::new(),
            risks: String::new(),
            requested_by: "morgan".into(),
            channel: channel.map(str::to_string),
            project: None,
            task: None,
            files: Vec::new(),
            decide_by: None,
            status,
            snoozed_until: None,
            asked: None,
            decision_note: None,
            decided_at: decided.map(str::to_string),
            created: created.into(),
            hire: (kind == Kind::Hire).then(|| loomfox_core::approval::Hire { fox: "ivy".into(), name: "Ivy".into(), ..Default::default() }),
            mail: None,
            workflow: None,
            browser: None,
            connector: None,
            access: None,
            simulator: None,
            plan: None,
            step: None,
            assignee: None,
            told: None,
            not_started: None,
            questions: Vec::new(),
            outcome: None,
            tries: Vec::new(),
            body: String::new(),
            file: std::path::PathBuf::new(),
            verified: true,
        }
    }

    #[test]
    fn a_channel_shows_its_asks_and_a_hire_joining_once_approved() {
        let approvals = [
            asked(1, Some("#shop-launch"), Kind::Hire, Status::Approved, "2026-12-12T12:40:00Z", Some("2026-12-12T12:42:00Z")),
            asked(2, Some("shop-launch"), Kind::Publish, Status::Pending, "2026-12-12T11:02:00Z", None),
            asked(3, Some("general"), Kind::Decision, Status::Pending, "2026-12-12T10:00:00Z", None),
            asked(4, None, Kind::Budget, Status::Pending, "2026-12-12T10:00:00Z", None),
            asked(5, Some("shop-launch"), Kind::Hire, Status::Declined, "2026-12-12T09:00:00Z", Some("2026-12-12T09:05:00Z")),
        ];
        let cards: Vec<StreamCard> = stream_cards(&approvals, &[], "shop-launch").into_iter().map(|(_, card)| card).collect();
        assert_eq!(cards, [StreamCard::Ask(5), StreamCard::Ask(2), StreamCard::Ask(1), StreamCard::Granted(1)]);
    }

    #[test]
    fn a_decided_ask_says_how_it_went() {
        let now = loomfox_core::time::parse_rfc3339("2026-12-12T13:00:00Z").unwrap();
        let hire = |status| asked(1, None, Kind::Hire, status, "2026-12-12T12:00:00Z", None);
        assert_eq!(outcome(&hire(Status::Pending), now), None);
        assert_eq!(outcome(&hire(Status::Approved), now), Some((Glyph::Done, "Hired")));
        assert_eq!(outcome(&asked(2, None, Kind::Publish, Status::Approved, "", None), now), Some((Glyph::Done, "Approved")));
        assert_eq!(outcome(&hire(Status::Declined), now), Some((Glyph::Idle, "Declined")));
        let mut later = hire(Status::Snoozed);
        later.snoozed_until = Some("2026-12-13T13:00:00Z".into());
        assert_eq!(outcome(&later, now), Some((Glyph::Paused, "Not now")));
        later.snoozed_until = Some("2026-12-12T12:30:00Z".into());
        assert_eq!(outcome(&later, now), None, "a snooze that ran out asks again");
    }

    #[test]
    fn a_hire_line_says_only_what_is_known() {
        assert_eq!(hire_line(Some("Wren"), Some("Claude Code"), Some(30.0)), "reports to Wren · Claude Code · $30/mo budget");
        assert_eq!(hire_line(None, Some(""), None), "");
        assert_eq!(hire_line(Some("you"), None, Some(4.5)), "reports to you · $4.50/mo budget");
    }

    #[test]
    fn a_runs_skill_changes_make_one_card_and_say_what_changed() {
        let change = |to: &str, added: &[&str], removed: &[&str]| SkillChange {
            to: to.into(),
            added: added.iter().map(|s| s.to_string()).collect(),
            removed: removed.iter().map(|s| s.to_string()).collect(),
        };
        let post = |id: &str, by: &str, run: Option<u32>, skills: Option<SkillChange>| Post {
            id: id.into(),
            by: by.into(),
            run,
            skills,
            ..Post::default()
        };
        let posts = [
            post("a", "morgan", Some(3), Some(change("juno", &["spec"], &[]))),
            post("b", "morgan", Some(3), Some(change("iris", &["qa", "cso"], &[]))),
            post("c", "GOD", None, None),
            post("d", "morgan", Some(3), Some(change("juno", &["to-spec"], &[]))),
            post("e", "morgan", Some(3), None),
            post("f", "loomfox:note", None, Some(change(COMPANY_LIBRARY, &["spec"], &[]))),
            post("g", "loomfox:note", None, Some(change("iris", &[], &["qa"]))),
            post("h", "GOD", None, None),
            post("i", "loomfox:note", None, Some(change("iris", &["qa"], &[]))),
        ];
        let (cards, folded) = skill_groups(&posts);
        assert_eq!(cards.len(), 3);
        assert_eq!(cards["a"], [change("juno", &["spec", "to-spec"], &[]), change("iris", &["qa", "cso"], &[])]);
        assert_eq!(cards["f"], [change(COMPANY_LIBRARY, &["spec"], &[]), change("iris", &[], &["qa"])]);
        assert_eq!(cards["i"], [change("iris", &["qa"], &[])]);
        assert_eq!(folded, ["b", "d", "g"].into_iter().map(String::from).collect());
        assert_eq!(skills_title(&cards["a"]), "Skills added · 2 bots · 4 skills");
        assert_eq!(skills_title(&cards["f"]), "Skills changed · 1 bot · 2 skills");
        assert_eq!(skills_title(&[change("iris", &[], &["qa"])]), "Skills removed · 1 bot · 1 skill");
    }

    #[test]
    fn a_run_that_ended_reads_its_time_tokens_and_cost_and_lands_in_its_channel() {
        use crate::data::ChannelRun;
        let session = |exit_code: Option<i32>| loomfox_core::usage::Session { started: 1000, exited: true, exit_code, ..Default::default() };
        let run = ChannelRun {
            n: 3,
            channel: "shop-launch".into(),
            ended: 1000 + 14 * 60 + 20,
            session: session(Some(0)),
            tokens: Some(41_200),
            usd: Some(0.62),
            ..ChannelRun::default()
        };
        assert_eq!(run_line(&run), "Run 3 · 14m · 41k tokens · $0.62");
        assert!(!run.failed());
        // Only what was recorded.
        assert_eq!(run_line(&ChannelRun { tokens: None, usd: None, ..run.clone() }), "Run 3 · 14m");
        assert_eq!(run_total_line(&run), "Run 3 total · 14m · 41k tokens · $0.62");
        assert_eq!(run_total_line(&ChannelRun { tokens: None, usd: None, session: Default::default(), ..run.clone() }), "Run 3");
        assert!(ChannelRun { session: session(Some(1)), ..run.clone() }.failed());
        let other = ChannelRun { n: 4, channel: "general".into(), ..run.clone() };
        let cards: Vec<StreamCard> = stream_cards(&[], &[run, other], "shop-launch").into_iter().map(|(_, card)| card).collect();
        assert_eq!(cards, [StreamCard::RunEnded(3)]);
    }

    #[test]
    fn a_budget_warning_says_spent_of_the_limit_and_the_next_first() {
        let budget = loomfox_core::Budget { limit: 6000, used: 4800, soft_pct: 80, ..loomfox_core::Budget::default() };
        assert_eq!(budget_line(budget, "2026-12"), "$48 of $60 · resets Jan 1");
        assert_eq!(budget_line(budget, "2026-03"), "$48 of $60 · resets Apr 1");
    }

    #[test]
    fn a_soul_gist_is_its_first_paragraph_of_words() {
        assert_eq!(soul_gist("# Ivy\n\nWarm, plain,\nshort sentences.\n\nMore.").as_deref(), Some("Warm, plain, short sentences."));
        assert_eq!(soul_gist("# Only a heading\n"), None);
    }
}

