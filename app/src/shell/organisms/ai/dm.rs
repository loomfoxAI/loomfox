//! A direct message conversation, as the AI Elements board draws it: your messages as bubbles at
//! the end of the column with "Answered in 12s" under them, each answer as a Message (portrait,
//! name, role, when) with Copy, Good, Bad and Retry under it (always on the newest answer, on
//! hover elsewhere). While a bot works, its row shows its steps as they come and what it asks
//! you, as a channel's does; the answer keeps them folded to one line above it. The lead's
//! drafting is a call with no session: it has no steps.

use gpui::{AnyElement, App, Context, SharedString, div, prelude::*, px};

use loomfox_core::activity::{self, verb};
use loomfox_core::run_trace::{Item, State, Trace};
use loomfox_core::workflow_chat::Turn;

use super::model::{self, Action};
use super::trace as ai;
use crate::data::{CompanyView, DispatchView, FoxView};
use crate::shell::Shell;
use crate::shell::atoms::arrive::{self, Arrivals, Entry};
use crate::shell::molecules::foxes::LinkLook;
use crate::shell::pages::approval_detail::clock;
use crate::shell::pages::onboarding::probed;
use crate::tokens::icons::{CIRCLE_CHECK, REFRESH_CCW, THUMBS_DOWN, THUMBS_DOWN_FILLED, THUMBS_UP, THUMBS_UP_FILLED, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// Your `rated` and `retried` lines about the DM with one bot: no task, `fox` the bot.
pub(in crate::shell) fn dm_events(company: &std::path::Path, fox: &str) -> Vec<activity::Event> {
    let mut events: Vec<activity::Event> = activity::recent(company, usize::MAX)
        .into_iter()
        .filter(|event| event.task.is_none() && event.fox.as_deref() == Some(fox) && (event.verb == verb::RATED || event.verb == verb::RETRIED))
        .collect();
    events.reverse();
    events
}

/// The turn of `trace` a DM's answer on its way is worked out in, asked for at `asked`: the last
/// one, once it began after that. Its session may have answered you before, and those steps are
/// over their own answers. With your message still `waiting` for the turn before it to end, that
/// turn.
fn current_turn(trace: &Trace, asked: Option<u64>, waiting: bool) -> Option<usize> {
    let last = trace.turns.len().checked_sub(1)?;
    (waiting || asked.is_none_or(|asked| trace.turns[last] >= asked)).then_some(last)
}

/// Whether `item` is something its agent did, not only that it thinks now.
fn is_step(item: &Item) -> bool {
    !matches!(item, Item::Thinking { state: State::Running, .. })
}

/// The key of the row that stands for a DM's answer on its way (see [`Shell::dm_busy_row`]).
pub(in crate::shell) const BUSY: &str = "busy";

impl Shell {
    /// Which of the shown DM's rows arrive this frame, and each turn's key. Your messages are
    /// there at once; an answer rises in, taking the busy row's place when it ends one.
    pub(in crate::shell) fn dm_arrivals(&self, narrow: bool, cx: &App) -> (Arrivals, Vec<String>) {
        let dm = &self.direct;
        let company = self.current_company().map(|company| company.path.display().to_string()).unwrap_or_default();
        let keys: Vec<String> = dm.turns.iter().enumerate().map(|(ix, turn)| format!("{ix}-{}", turn.ts)).collect();
        let mut rows: Vec<(String, Entry)> =
            keys.iter().zip(&dm.turns).map(|(key, turn)| (key.clone(), if turn.yours() { Entry::Quick } else { Entry::Rise })).collect();
        if dm.busy.is_some() {
            rows.push((BUSY.to_string(), Entry::Rise));
        }
        (arrive::arrivals(&format!("dm-{company}-{}-{narrow}", dm.fox), &rows, dm.busy.is_some(), cx), keys)
    }

    /// The answer on its way, shaped as the answer will be (the bot's face and name over its
    /// words) so the answer takes its place without a jump: "Thinking · 12s" ("Drafting" for
    /// the lead) with its live line until its first step, then this turn's steps as they come
    /// over "Working for 38s", or over what its agent asks you (a command with Allow once).
    /// While its run waits for your OK to work in its DM folder, it says so instead, with the
    /// request in Needs you a click away. A bot's answer (not the lead's draft, a call with no
    /// session) has Stop, and Esc beside it.
    pub(in crate::shell) fn dm_busy_row(&self, bot: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let dm = &self.direct;
        let held = self
            .current_company()
            .and_then(|company| loomfox_core::workflow_chat::held_by(&company.path, &dm.fox, &company.home.approvals).map(|item| item.n));
        if let Some(n) = held {
            return self.dm_held_row(bot, n, t!("dm.held", who = bot.name.clone()).into_owned(), theme, cx);
        }
        let now = loomfox_core::time::now_secs();
        let waits = dm.waits_words(&bot.name);
        let secs = now.saturating_sub(dm.busy_since.unwrap_or(now));
        let verb = if self.direct_drafting() { "dm.drafting" } else { "dm.thinking" };
        let words = t!(verb, time = crate::shell::molecules::chat::short_elapsed(secs)).into_owned();
        let face = self.bot_link("dm-busy-face", &bot.id, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&bot.name, bot.portrait.as_ref(), 24.0), cx);
        let name = self.bot_link("dm-busy-name", &bot.id, LinkLook::Name, bot.name.clone(), cx);
        let role = bot.role.as_deref().map(crate::shell::organisms::workflow_chat::role_label);
        let head = ai::message_head_by(face, name, role, None, None);
        let stop = (!self.direct_drafting()).then(|| {
            self.co.esc_dm.set(true);
            crate::shell::molecules::chat::stop_with_esc(probed(
                "dm-stop",
                ai::pill("dm-stop".into(), t!("ch.stop").to_string(), false, true).on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.stop_dm(cx);
                })),
            ))
        });
        let live = self.current_company().filter(|_| !self.direct_drafting()).and_then(|company| Some((company, self.dm_live_run(company)?)));
        let mut body: Vec<AnyElement> = Vec::new();
        let mut asks = false;
        let mut working = None;
        if let Some((company, run)) = live {
            let trace = crate::shell::organisms::run_trace::trace_of(run);
            let request = self.asked_command(company, run, now);
            let trace = if request.is_some() { crate::shell::organisms::run_trace::before_asked(trace) } else { trace };
            let turn = current_turn(&trace, dm.busy_since, waits.is_some());
            let key = format!("dm-run-{}-{}", run.n, turn.unwrap_or_default());
            if turn.is_some_and(|turn| trace.turn_items(turn).any(|(_, item, _)| is_step(item))) {
                body.extend(self.trace_view_of(company, run, &trace, turn, None, &key, theme, cx));
                working = match crate::shell::organisms::run_trace::turn_of(run) {
                    crate::data::Turn::Working { since } => Some((trace.clone(), turn.map_or(since, |turn| trace.turns[turn]), key.clone())),
                    _ => None,
                };
            }
            // What its agent asks you, answered right here when it is a command request.
            let ask = match request {
                Some(item) => Some(probed("dm-asks", self.approval_card(company, item, now, theme, cx))),
                None => self.question_card(company, run, &trace, &format!("{key}-ask"), theme, cx).map(|card| probed("dm-asks", card)),
            };
            // It waits on you, also when its steps above already show what for: never "Thinking".
            asks = ask.is_some() || crate::shell::organisms::run_trace::turn_of(run) == crate::data::Turn::Asking;
            body.extend(ask);
        }
        let line = match working.filter(|_| !asks) {
            Some((trace, since, key)) => self.working_line(&trace, since, stop.map(IntoElement::into_any_element), &key, theme, cx),
            None => div()
                .min_h(px(22.75))
                .flex()
                .items_center()
                .gap(px(10.0))
                .text_size(px(14.0))
                .font_features(crate::tokens::fonts::numeric())
                // It waits on you, not the other way round: Stop alone.
                .children((!asks).then(|| probed("dm-busy-line", crate::shell::molecules::chat::live_line(&format!("dm-busy-{}", bot.id), words, theme, cx))))
                .children(stop)
                .into_any_element(),
        };
        body.push(line);
        // Your last message isn't with the bot yet: why, so it never looks lost.
        let waits = waits.map(|words| probed("dm-waits", div().text_size(px(13.0)).text_color(theme.muted_foreground).child(words)));
        body.extend(waits);
        probed("dm-busy", self.bot_message("dm-busy-row", head, body))
    }

    /// The run that answers the shown conversation now: its bot's latest live one.
    fn dm_live_run<'a>(&self, company: &'a CompanyView) -> Option<&'a DispatchView> {
        company.home.dispatches.iter().filter(|run| run.direct() && run.live && run.worker.as_deref() == Some(self.direct.fox.as_str())).max_by_key(|run| run.n)
    }

    /// The runs that answered in the shown conversation, by number, each with its trace.
    pub(in crate::shell) fn dm_answer_runs(&self) -> std::collections::HashMap<u32, (DispatchView, Trace)> {
        let answered: std::collections::HashSet<u32> = self.direct.turns.iter().filter(|turn| !turn.yours()).filter_map(|turn| turn.run).collect();
        let Some(company) = self.current_company().filter(|_| !answered.is_empty()) else { return Default::default() };
        let runs = company.home.dispatches.iter().filter(|run| run.direct() && answered.contains(&run.n));
        runs.map(|run| (run.n, (run.clone(), crate::shell::organisms::run_trace::trace_of(run)))).filter(|(_, (_, trace))| !trace.is_empty()).collect()
    }

    /// For screenshots: the open DM's answer on its way, for 12s (nothing runs).
    #[cfg(feature = "screenshot")]
    pub(crate) fn screenshot_dm_busy(&mut self, cx: &mut Context<Self>) {
        let who = self.current_company().and_then(|company| company.profile(&self.direct.fox)).map(|bot| bot.name.clone()).unwrap_or_default();
        self.direct.busy = Some(t!("dm.writing_who", who = who).into_owned());
        self.direct.busy_since = Some(loomfox_core::time::now_secs() - 12);
        self.tick_while_live(cx);
        cx.notify();
    }

    /// Stop on a DM's answer on its way: ends the bot's live DM run, and the conversation
    /// stops waiting for its reply. False when no run of it is live (not started yet, or held
    /// in Needs you): nothing is stopped.
    pub(in crate::shell) fn stop_dm(&mut self, cx: &mut Context<Self>) -> bool {
        if self.direct.busy.is_none() || self.direct_drafting() {
            return false;
        }
        let Some(open) = self.current_company().and_then(|company| loomfox_core::Company::open(&company.path)) else { return false };
        let live = loomfox_core::workflow_chat::dm_runs(&open, &self.direct.fox).into_iter().rev().find(|run| run.ended.is_none());
        let Some(run) = live else { return false };
        self.stop_session(run.session_file, cx);
        // Its reply, if one still comes, is read with the conversation; nothing waits on it.
        self.direct.busy = None;
        self.direct.busy_since = None;
        self.direct.run += 1;
        cx.notify();
        true
    }

    /// [`Self::dm_busy_row`] while the run waits on request `n` in Needs you: `words` ("Waiting for
    /// your OK to work in its folder", "… to run date -u"), and Open in Needs you.
    fn dm_held_row(&self, bot: &FoxView, n: u32, words: String, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let face = self.bot_link("dm-busy-face", &bot.id, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&bot.name, bot.portrait.as_ref(), 24.0), cx);
        let name = self.bot_link("dm-busy-name", &bot.id, LinkLook::Name, bot.name.clone(), cx);
        let role = bot.role.as_deref().map(crate::shell::organisms::workflow_chat::role_label);
        let head = ai::message_head_by(face, name, role, None, None);
        let open = crate::shell::pages::approval_detail::link_text("dm-held-open", t!("dm.held_open"))
            .on_click(cx.listener(move |this, _, _, cx| this.go(crate::shell::templates::companies::Page::Approval(n), cx)));
        let line = div()
            .min_h(px(22.75))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .text_size(px(14.0))
            .child(div().text_color(theme.muted_foreground).child(SharedString::from(words)))
            .child(probed("dm-held-open", open))
            .into_any_element();
        probed("dm-busy", self.bot_message("dm-busy-row", head, vec![line]))
    }

    /// Turn `ix` of the conversation with `bot`: your bubble, or the bot's Message, under the
    /// folded steps of the turn of `run` it came in.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn dm_turn(&self, bot: &FoxView, ix: usize, run: Option<&(DispatchView, Trace)>, extra: Vec<AnyElement>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let dm = &self.direct;
        let turn = &dm.turns[ix];
        let now = loomfox_core::time::now_secs();
        let at = |turn: &Turn| loomfox_core::time::parse_rfc3339(&turn.ts);
        let files = crate::shell::molecules::composer::message_files(&format!("dm-turn-{ix}"), &turn.files, theme);
        // A run's reply shows without its action block (the card under it shows that).
        let shown = if turn.run.is_some() { loomfox_core::chat_actions::split(&turn.text).0 } else { turn.text.clone() };
        let text = self.chat_text(&format!("turn-{ix}"), &shown, self.current_company(), theme, cx);
        if turn.yours() {
            let body = div().flex().flex_col().gap_2().child(text).children(files).into_any_element();
            let ok: gpui::Hsla = gpui::rgb(0xAAA9AD).into();
            let mut said: Vec<AnyElement> = Vec::new();
            if dm.events.iter().any(|event| event.verb == verb::RETRIED && event.detail.as_deref() == Some(turn.ts.as_str())) {
                said.push(ai::delivery_line(icon(REFRESH_CCW).size(px(12.0)).text_color(ok).into_any_element(), t!("tchat.retried").into(), ok));
            }
            let mine = loomfox_core::turn::message_key(&dm.turns[..=ix]).unwrap_or_default();
            let answered = dm.turns[ix + 1..].iter().take_while(|next| !next.yours()).find(|next| !next.failed && !crate::shell::organisms::workflow_chat::answers_earlier(next, &mine)).and_then(at).zip(at(turn)).and_then(|(answer, sent)| model::answered_words(sent, answer));
            if let Some(words) = answered {
                said.push(ai::delivery_line(icon(CIRCLE_CHECK).size(px(12.0)).text_color(ok).into_any_element(), words, ok));
            }
            // While its answer is on its way, the room "Answered in 12s" will take is held, so
            // the answer comes in where the busy row was, without the column stepping down.
            if said.is_empty() && dm.busy.is_some() && ix + 1 == dm.turns.len() {
                said.push(div().h(px(16.0)).into_any_element());
            }
            let line = (!said.is_empty()).then(|| div().flex().items_center().gap(px(10.0)).children(said).into_any_element());
            return probed(format!("dm-turn-{ix}"), ai::bubble(body, line));
        }
        let key = format!("dm-t{ix}");
        let face = self.bot_link(format!("dm-turn-face-{ix}"), &bot.id, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&bot.name, bot.portrait.as_ref(), 24.0), cx);
        let name = self.bot_link(format!("dm-turn-name-{ix}"), &bot.id, LinkLook::Name, bot.name.clone(), cx);
        // The role, then which agent and model wrote it ("Engineer · Codex · Default"), so a
        // switch in the model menu shows in the history.
        // The agent's mark leads its words, as in the composer's Agent pill.
        let wrote = self.written_by_words(turn.agent.as_deref(), turn.model.as_deref()).map(|words| {
            let agent = turn.agent.clone().unwrap_or_default();
            let name = self.agents.spec(&agent).map(|spec| spec.name.clone()).unwrap_or_else(|| agent.clone());
            (crate::shell::atoms::logos::agent_mark(&agent, &name, 14.0).into_any_element(), words)
        });
        let role = bot.role.as_deref().map(crate::shell::organisms::workflow_chat::role_label);
        let head = ai::message_head_by(face, name, role, wrote, at(turn).map(|when| clock(when, now)));
        // Why it couldn't answer, in its place in the conversation; Try again on the newest.
        if turn.failed {
            let retry = (ix + 1 == dm.turns.len() && dm.busy.is_none()).then(|| {
                probed(
                    "dm-retry",
                    Button::new("dm-retry", t!("dm.try_again").to_string())
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .on_click(cx.listener(|this, _, window, cx| this.direct_ask(window, cx))),
                )
            });
            let body = vec![
                probed(format!("dm-failed-{ix}"), div().text_sm().text_color(theme.destructive).child(turn.text.clone())),
                div().flex().children(retry).into_any_element(),
            ];
            return crate::shell::pages::onboarding::probed_shrink(format!("dm-turn-{ix}"), self.bot_message(&key, head, body));
        }
        let latest = !dm.turns[ix + 1..].iter().any(|later| !later.yours()) && dm.busy.is_none();
        let mut body: Vec<AnyElement> = match (run, self.current_company()) {
            (Some((run, trace)), Some(company)) => self.answer_trace(company, run, trace, at(turn), false, None, &format!("dm-trace-{ix}"), theme, cx),
            _ => Vec::new(),
        };
        body.push(ai::answer(div().flex().flex_col().gap_2().child(text).children(files).into_any_element()));
        body.extend(extra);
        body.push(self.dm_actions(bot, ix, &key, latest, theme, cx));
        // Shrinkable, so the answer wraps inside the column instead of running under the draft.
        crate::shell::pages::onboarding::probed_shrink(format!("dm-turn-{ix}"), self.bot_message(&key, head, body))
    }

    /// Copy, Good, Bad and Retry under answer `ix`. Good and Bad are `rated` lines (no task,
    /// `fox` the bot); Retry, on the newest answer only, sends your message before it again.
    fn dm_actions(&self, bot: &FoxView, ix: usize, key: &str, latest: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let dm = &self.direct;
        let turn = &dm.turns[ix];
        let before = dm.turns[..ix].iter().rposition(Turn::yours);
        let rating = model::rating(dm.events.iter(), &turn.ts);
        let mut row: Vec<AnyElement> = Vec::new();
        for action in model::actions(!turn.text.trim().is_empty(), false, latest, before.is_some()) {
            let name = format!("{key}-{}", action.tip().to_lowercase().replace(' ', "-"));
            let element = match action {
                Action::Copy => self.ai_copy(key, turn.text.clone(), theme, cx),
                Action::Good | Action::Bad => {
                    let good = action == Action::Good;
                    let on = rating == Some(good);
                    let glyph = match (good, on) {
                        (true, true) => THUMBS_UP_FILLED,
                        (true, false) => THUMBS_UP,
                        (false, true) => THUMBS_DOWN_FILLED,
                        (false, false) => THUMBS_DOWN,
                    };
                    let (fox, ts) = (bot.id.clone(), turn.ts.clone());
                    let button = ai::icon_button(name.clone(), glyph, on).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let Some(company) = this.current_company().map(|company| company.path.clone()) else { return };
                        let word = if on { "cleared" } else if good { "good" } else { "bad" };
                        activity::append(&company, &activity::Event::new(verb::RATED).fox(Some(&fox)).detail(format!("{word} {ts}")));
                        this.direct.events = dm_events(&company, &fox);
                        cx.notify();
                    }));
                    probed(name.clone(), ai::tip(format!("{name}-tip"), action.label(), button))
                },
                Action::Retry => {
                    let Some(before) = before else { continue };
                    let (turn, fox) = (dm.turns[before].clone(), bot.id.clone());
                    let button = ai::icon_button(name.clone(), REFRESH_CCW, false).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if !this.direct_retry(&turn, window, cx) {
                            return;
                        }
                        // The message it sent reads "Retried", by its time.
                        let Some(company) = this.current_company().map(|company| company.path.clone()) else { return };
                        if let Some(sent) = this.direct.turns.last().filter(|turn| turn.yours()) {
                            activity::append(&company, &activity::Event::new(verb::RETRIED).fox(Some(&fox)).detail(sent.ts.clone()));
                        }
                        this.direct.events = dm_events(&company, &fox);
                        cx.notify();
                    }));
                    probed(name.clone(), ai::tip(format!("{name}-tip"), action.label(), button))
                },
            };
            row.push(element);
        }
        let group = SharedString::from(format!("{key}-msg"));
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .ml(px(-6.0))
            .when(!latest, |this| this.invisible().group_hover(group, |style| style.visible()))
            .children(row)
            .into_any_element()
    }
}
