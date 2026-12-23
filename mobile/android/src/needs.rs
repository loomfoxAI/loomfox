//! Needs you: everything waiting on you, in every company on every paired computer, oldest
//! first (boards v1-needs-1 to v1-needs-7). A command is Approve or Decline; a folder is Not now
//! here and Allow on the computer, since a grant lasts; a bot's message is answered in its
//! detail. Answering here or on any computer clears it everywhere.

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_link::proto::Request;

use crate::android::top_app_bar::TopAppBar;
use crate::app::{Net, Root, update_root};
use crate::icons::{
    ARROW_LEFT, CHECK, CIRCLE_DOT, CLOCK, FOLDER, LAPTOP, SEND, SETTINGS, TERMINAL, TRIANGLE_ALERT, WIFI_OFF, icon,
};
use crate::style::{self, BAD, CARD, CARD_EDGE, DIM, FIELD_EDGE, LINE, MUTED, OK, ON_ORANGE, ORANGE, PAGE, RAISED, SOFT, TEXT, color};
use crate::touch::safe_area;
use crate::view::{self, NeedExt, NeedView, Step};
use crate::{probe, when};

impl Root {
    /// The list, its empty state, or why there is nothing to show.
    pub fn needs_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = self.all_needs();
        let reachable: Vec<&str> = self.computers.iter().filter(|computer| computer.net != Net::Unreachable).map(|computer| computer.name()).collect();
        let unreachable: Vec<&str> = self.computers.iter().filter(|computer| computer.net == Net::Unreachable).map(|computer| computer.name()).collect();
        let several = self.computers.len() > 1;
        let companies: usize = {
            let mut keys: Vec<&str> = all.iter().map(|(_, need)| need.company()).collect();
            keys.sort();
            keys.dedup();
            keys.len()
        };
        let all_companies: usize = self.computers.iter().map(|computer| computer.companies.len()).sum();

        // The line under the title says the phone is connected, so an empty list isn't taken
        // for a broken link.
        let (live, line) = if reachable.is_empty() && !unreachable.is_empty() {
            (false, if crate::jvm::online() { format!("{} · not reachable", names(&unreachable)) } else { "This phone is offline".to_string() })
        } else {
            let to = if several { format!("Connected to {} of {} computers", reachable.len(), self.computers.len()) } else { format!("Connected to {}", reachable.first().copied().unwrap_or("")) };
            let to = if several && unreachable.is_empty() { format!("Connected to {} computers", self.computers.len()) } else { to };
            let count = match (all.len(), companies) {
                (0, _) => plural(all_companies, "company", "companies"),
                (n, 1) => format!("{n} waiting"),
                (n, c) if !several => format!("{n} waiting in {c} companies"),
                (n, _) => format!("{n} waiting"),
            };
            (true, format!("{to} · {count}"))
        };
        probe::say(&line);
        let subtitle = div()
            .px(px(16.))
            .pt(px(2.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(color(MUTED))
            .child(div().flex_none().size(px(7.)).rounded_full().bg(color(if live { OK } else { ORANGE })))
            .child(div().min_w_0().truncate().child(line));

        let away = self.turned_away_cards(cx);
        let content: AnyElement = if self.computers.iter().all(|computer| computer.net == Net::Opening) {
            div().into_any_element()
        } else if reachable.is_empty() {
            offline_state(&names(&unreachable), cx).pt(px(120.)).into_any_element()
        } else if all.is_empty() {
            div()
                .pt(px(140.))
                .child(style::state(
                    CHECK,
                    OK,
                    "Nothing needs you",
                    "No bot in any of your companies is waiting on you. When one asks to run a command, open a folder or has a question, it shows up here.",
                ))
                .into_any_element()
        } else {
            let keys: Vec<String> = all.iter().map(|(ix, need)| self.settle_key(*ix, need)).collect();
            let all: Vec<(usize, NeedView)> = all.into_iter().map(|(ix, need)| (ix, need.clone())).collect();
            self.place_cards(&keys);
            let cards: Vec<AnyElement> = all.iter().map(|(ix, need)| self.card(*ix, need, several, cx)).collect();
            div().pt(px(14.)).px(px(16.)).pb(px(24.)).flex().flex_col().gap(px(10.)).children(cards).into_any_element()
        };

        TopAppBar::new("needs-bar", "Needs you")
            .action("settings", SETTINGS, {
                let root = Root::weak(cx);
                move |_, cx| update_root(&root, cx, |root, cx| root.open_settings(cx))
            })
            .large(true)
            .title_weight(FontWeight::BOLD)
            .child(subtitle)
            .when(!away.is_empty(), |bar| bar.child(div().pt(px(14.)).px(px(16.)).flex().flex_col().gap(px(10.)).children(away)))
            .child(content)
    }

    /// A computer that has turned this phone away for a while: forget it here only if you
    /// removed the phone there. The phone keeps trying until you do.
    fn turned_away_cards(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.computers
            .iter()
            .filter(|computer| computer.turned_away)
            .map(|computer| {
                let name = computer.name().to_string();
                let key = computer.mac.computer.key.clone();
                div()
                    .bg(color(CARD))
                    .border_1()
                    .border_color(color(CARD_EDGE))
                    .rounded(px(16.))
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(ask(&format!("{name} keeps turning this phone away")))
                    .child(why_line(&format!("If you removed this phone in Settings › Phones on {name}, forget {name} here. If not, it may be busy, and this phone keeps trying.")))
                    .child(
                        style::small(SharedString::from(format!("forget-{key}")), format!("Forget {name}"), false)
                            .full_width()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(at) = this.computers.iter().position(|computer| computer.mac.computer.key == key) {
                                    this.forget(at, cx);
                                }
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// One need in the list (`.card`).
    fn card(&self, computer: usize, need: &NeedView, several: bool, cx: &mut Context<Self>) -> AnyElement {
        let key = self.need_key(computer, need);
        let busy = self.busy.contains(&key);
        let error = self.errors.get(&key).cloned();
        let on = self.computers[computer].name().to_string();
        let on_tag = several.then(|| tag(LAPTOP, format!("on {on}")));
        let who = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(color(DIM))
            .child(face(need.who(), 24.))
            .child(div().flex_none().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(color(TEXT)).child(need.who().to_string()))
            .child(div().min_w_0().truncate().child(need.company_name().to_string()))
            .children(probe::target(|| format!("card-{}", need.key())))
            .child(div().ml_auto().flex_none().flex().items_center().gap(px(4.)).child(icon(CLOCK).size(px(12.)).text_color(color(DIM))).child(when::ago(need.asked())));

        let open = {
            let need = need.clone();
            cx.listener(move |this, _, window, cx| this.open(computer, need.clone(), window, cx))
        };
        probe::say(need.who());
        probe::say(need.company_name());
        let mut card = div()
            .id(SharedString::from(format!("card-{key}")))
            .relative()
            .bg(color(CARD))
            .border_1()
            .border_color(color(CARD_EDGE))
            .rounded(px(16.))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(who)
            .on_click(open);

        match need {
            NeedView::Command { title, call, place, agent, hash, company, n, extra, cwd, cwd_usual, .. } => {
                card = card.child(ask(title));
                if call.is_empty() {
                    card = card.child(unchecked_line());
                } else {
                    card = card.child(command_box(call, false));
                    if !extra.is_empty() {
                        card = card.child(extra_line(extra));
                    }
                    if !cwd_usual {
                        card = card.child(outside_warning(cwd));
                    }
                    card = card.child(tag(FOLDER, format!("{place} · {agent}")).children(on_tag));
                }
                let (approve, decline) = (
                    Request::AllowCommand { company: company.clone(), n: *n, hash: hash.clone() },
                    Request::DeclineCommand { company: company.clone(), n: *n },
                );
                let (need_a, need_d, need_o) = (need.clone(), need.clone(), need.clone());
                let settle = self.settle_key(computer, need);
                // A command whose card can't show all of it (outside its project, more it does,
                // anything hidden in its text, or no hash) is approved only from its own page.
                let first = if !needs_a_look(need) {
                    style::small(SharedString::from(format!("approve-{key}")), "Approve", true)
                        .full_width()
                        .disabled(busy || hash.is_empty())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.settled(&settle) {
                                this.answer(computer, need_a.clone(), approve.clone(), "approved", cx);
                            }
                        }))
                } else {
                    style::small(SharedString::from(format!("review-{key}")), "Review", true)
                        .full_width()
                        .on_click(cx.listener(move |this, _, window, cx| this.open(computer, need_o.clone(), window, cx)))
                };
                card = card.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().child(first))
                        .child(
                            div().flex_1().child(
                                style::small(SharedString::from(format!("decline-{key}")), "Decline", false)
                                    .full_width()
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| this.answer(computer, need_d.clone(), decline.clone(), "declined", cx))),
                            ),
                        ),
                );
            },
            NeedView::Folder { title, why, company, n, .. } => {
                card = card.child(ask(title)).child(why_line(why));
                let not_now = Request::FolderNotNow { company: company.clone(), n: *n };
                let need_n = need.clone();
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(tag(LAPTOP, format!("Allow this on {on}")).flex_1().text_size(px(14.)).text_color(color(SOFT)))
                        .child(
                            style::small(SharedString::from(format!("notnow-{key}")), "Not now", false)
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| this.answer(computer, need_n.clone(), not_now.clone(), "not now", cx))),
                        ),
                );
            },
            NeedView::Message { from, kind, subject, body, .. } => {
                let asked = if kind == "question" { format!("{from} asks: {subject}") } else { format!("{from}: {subject}") };
                // The card shows the start of the message as one paragraph: a clamp of text with
                // line breaks in it cuts each line at the edge instead of ending in an ellipsis.
                let preview = body.split_whitespace().collect::<Vec<_>>().join(" ");
                card = card.child(ask(&asked)).child(why_line(&preview).line_clamp(2).text_ellipsis()).children(on_tag);
                let need_r = need.clone();
                card = card.child(
                    style::small(SharedString::from(format!("reply-{key}")), "Reply", true)
                        .full_width()
                        .on_click(cx.listener(move |this, _, window, cx| this.open(computer, need_r.clone(), window, cx))),
                );
            },
            NeedView::OnMac { title, .. } => {
                card = card.child(ask(title)).child(tag(LAPTOP, format!("Answer this on {on}")).text_size(px(14.)).text_color(color(SOFT)));
            },
        }
        card.children(error.map(error_line)).into_any_element()
    }

    /// A need opened in full: the command, folder or question, with its answer at the bottom.
    pub fn need_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(opened) = self.opened.as_ref() else { return div() };
        let bottom = if opened.reply.is_some() { style::bottom_inset(window, cx) } else { safe_area(window, cx).bottom };
        let computer = opened.computer;
        let need = opened.need.clone();
        let on = self.computers.get(computer).map(|computer| computer.name().to_string()).unwrap_or_default();
        let key = self.need_key(computer, &need);
        let since = opened.since;
        let busy = self.busy.contains(&key);
        let error = self.errors.get(&key).cloned();
        let answered = opened.answered.clone();
        let sent = opened.sent.clone();
        let reply = opened.reply.clone();
        let root = Root::weak(cx);

        let status = match &answered {
            None => pill("Waiting for you", ORANGE, None),
            Some((said, _)) => pill(&capital(said), OK, Some(CHECK)),
        };
        let byline = match (&need, &answered) {
            (_, Some(_)) => format!("{} · answered", agent_of(&need)),
            _ => format!("{} · waiting {}", agent_of(&need), when::ago(need.asked())),
        }
        .trim_start_matches(" · ")
        .to_string();
        probe::say(need.who());
        probe::say(&byline);
        let who = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(face(need.who(), 40.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(need.who().to_string()))
                    .child(div().text_size(px(13.)).line_height(px(18.)).text_color(color(DIM)).truncate().child(byline)),
            )
            .child(div().ml_auto().child(status));

        let mut body = div().px(px(16.)).pt(px(4.)).pb(px(24.)).flex().flex_col().gap(px(14.)).child(who);
        let bar: Vec<AnyElement>;
        match &need {
            NeedView::Command { bot, title, why, call, place, company_name, task, steps, cwd, cwd_usual, extra, hash, company, n, .. } => {
                body = body.child(heading(title));
                if !why.is_empty() {
                    body = body.child(why_line(why).text_size(px(15.)).line_height(px(21.)));
                }
                if call.is_empty() {
                    body = body.child(unchecked_line()).child(tag(FOLDER, company_name.clone()));
                } else {
                    body = body.child(command_box(call, true));
                    if !extra.is_empty() {
                        body = body.child(extra_line(extra));
                    }
                    if !cwd_usual {
                        body = body.child(outside_warning(cwd));
                    }
                    body = body.child(tag(FOLDER, format!("{place} · {company_name}")));
                }
                if let Some(task) = task {
                    body = body.child(task_steps(&format!("{} · {}", task.id, task.title), steps, answered.is_none()));
                }
                bar = match &answered {
                    Some((said, at)) => vec![
                        done_line(&format!("You {said} this at {}", when::clock(*at)), OK).into_any_element(),
                        style::foot(if said == "approved" { format!("{bot} goes on now. {on} runs the command.") } else { format!("{bot} won’t run it.") }).into_any_element(),
                    ],
                    None => {
                        let approve = Request::AllowCommand { company: company.clone(), n: *n, hash: hash.clone() };
                        let decline = Request::DeclineCommand { company: company.clone(), n: *n };
                        let (need_a, need_d) = (need.clone(), need.clone());
                        let mut buttons = Vec::new();
                        buttons.push(
                            style::primary("approve", "Approve")
                                .disabled(busy || hash.is_empty())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if since.elapsed() >= std::time::Duration::from_millis(500) {
                                        this.answer(computer, need_a.clone(), approve.clone(), "approved", cx);
                                    }
                                }))
                                .into_any_element(),
                        );
                        buttons.push(
                            style::secondary("decline", "Decline")
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| this.answer(computer, need_d.clone(), decline.clone(), "declined", cx)))
                                .into_any_element(),
                        );
                        buttons.push(style::foot(format!("{bot} waits until you decide. {on} runs the command, not this phone.")).text_center().px(px(4.)).into_any_element());
                        buttons
                    },
                };
            },
            NeedView::Folder { bots, title, why, folder, company_name, project, task, company, n, .. } => {
                let bot = bots.first().cloned().unwrap_or_default();
                body = body.child(heading(title)).child(why_line(why).text_size(px(15.)).line_height(px(21.)));
                let place = if project.is_empty() { format!("In {company_name}") } else { format!("In {company_name} · {project} project") };
                body = body.child(
                    div()
                        .bg(color(CARD))
                        .border_1()
                        .border_color(color(CARD_EDGE))
                        .rounded(px(14.))
                        .px(px(14.))
                        .py(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(icon(FOLDER).size(px(20.)).text_color(color(MUTED)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(div().text_size(px(16.)).line_height(px(21.)).child(folder.clone()))
                                .child(div().text_size(px(13.)).line_height(px(18.)).text_color(color(DIM)).child(place)),
                        ),
                );
                if let Some(task) = task {
                    body = body.child(tag(CLOCK, format!("{bot} is paused on {task} until you answer")));
                }
                bar = match &answered {
                    Some((_, at)) => vec![
                        done_line(&format!("You said not now at {}", when::clock(*at)), OK).into_any_element(),
                        style::foot(format!("{bot} goes on without this folder. Allow it on {on} any time.")).into_any_element(),
                    ],
                    None => {
                        let not_now = Request::FolderNotNow { company: company.clone(), n: *n };
                        let need_n = need.clone();
                        vec![
                            done_line(&format!("Allow this on {on}"), TEXT).icon_data(LAPTOP).justify_center().into_any_element(),
                            style::foot(format!("Open Loomfox on {on} to give {bot} this folder.")).text_center().px(px(4.)).pb(px(4.)).into_any_element(),
                            style::secondary("not-now", "Not now")
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| this.answer(computer, need_n.clone(), not_now.clone(), "not now", cx)))
                                .into_any_element(),
                        ]
                    },
                };
            },
            NeedView::Message { from, subject, body: text, choices, company, id, channel, thread, .. } => {
                probe::say(text);
                body = body.child(heading(subject)).child(div().text_size(px(15.5)).line_height(px(22.)).text_color(color(SOFT)).child(text.clone()));
                if answered.is_none() {
                    for (ix, choice) in choices.iter().enumerate() {
                        let request = view::answer_request(company, id, channel, thread, choice.clone());
                        let need_c = need.clone();
                        probe::say(choice);
                        body = body.child(
                            div()
                                .id(("choice", ix))
                                .relative()
                                .children(probe::target(|| format!("choice-{ix}")))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .min_h(px(48.))
                                .px(px(14.))
                                .rounded(px(14.))
                                .border_1()
                                .border_color(color(FIELD_EDGE))
                                .bg(color(CARD))
                                .text_size(px(15.5))
                                .font_weight(FontWeight::MEDIUM)
                                .active(|s| s.bg(color(RAISED)))
                                .child(div().w(px(16.)).flex_none().font_weight(FontWeight::SEMIBOLD).text_color(color(DIM)).child(format!("{}", ix + 1)))
                                .child(choice.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !busy {
                                        this.answer(computer, need_c.clone(), request.clone(), "answered", cx);
                                    }
                                })),
                        );
                    }
                }
                bar = match &answered {
                    Some((_, at)) => vec![
                        done_line(&format!("You answered at {}", when::clock(*at)), OK).into_any_element(),
                        style::foot(sent.clone().unwrap_or_else(|| format!("{from} has your answer."))).into_any_element(),
                    ],
                    None => {
                        let text = reply.as_ref().map(|reply| reply.read(cx).text().to_string()).unwrap_or_default();
                        let ready = !text.trim().is_empty() && !busy;
                        let (company, id, channel, thread, need_s, reply_s) = (company.clone(), id.clone(), channel.clone(), thread.clone(), need.clone(), reply.clone());
                        let send = cx.listener(move |this, _, window, cx| {
                            let Some(input) = reply_s.as_ref() else { return };
                            let text = input.read(cx).text().trim().to_string();
                            if text.is_empty() {
                                return;
                            }
                            input.update(cx, |input, cx| input.set_text("", window, cx));
                            this.answer(computer, need_s.clone(), view::answer_request(&company, &id, &channel, &thread, text), "answered", cx);
                        });
                        vec![
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .px(px(4.))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color(DIM))
                                .child(face(from, 16.))
                                .child({
                                    let who = format!("{from} answers");
                                    probe::say(&who);
                                    who
                                })
                                .into_any_element(),
                            div()
                                .flex()
                                .items_end()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_h(px(40.))
                                        .rounded(px(20.))
                                        .border_1()
                                        .border_color(color(FIELD_EDGE))
                                        .bg(color(CARD))
                                        .px(px(14.))
                                        .py(px(8.))
                                        .children(reply.clone()),
                                )
                                .child(
                                    div()
                                        .id("send")
                                        .flex_none()
                                        .size(px(40.))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(color(if ready { ORANGE } else { RAISED }))
                                        .when(!ready, |b| b.border_1().border_color(color(FIELD_EDGE)))
                                        .child(icon(SEND).size(px(18.)).text_color(color(if ready { ON_ORANGE } else { 0x5F5E63 })))
                                        .when(ready, |b| b.on_click(send)),
                                )
                                .into_any_element(),
                        ]
                    },
                };
            },
            NeedView::OnMac { title, .. } => {
                body = body.child(heading(title));
                bar = vec![
                    done_line(&format!("Answer this on {on}"), TEXT).icon_data(LAPTOP).justify_center().into_any_element(),
                    style::foot(format!("Open Loomfox on {on} to decide it.")).text_center().into_any_element(),
                ];
            },
        }

        let mut bar = bar;
        if let Some(error) = error {
            bar.insert(0, error_line(error));
        }
        let back = move |_: &mut Window, cx: &mut gpui::App| update_root(&root, cx, |root, cx| {
            root.back(cx);
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(PAGE))
            .child(TopAppBar::new("need-bar", "").navigation(ARROW_LEFT, back))
            .child(div().id("need-body").flex_1().min_h_0().overflow_y_scroll().child(body))
            .child(style::bottom_bar(bottom, bar).border_t_1().border_color(color(LINE)))
    }
}

/// What shows while no computer can be reached (v1-offline-tailscale), with Try again.
pub fn offline_state(name: &str, cx: &mut Context<Root>) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(18.))
        .child(if crate::jvm::online() {
            style::state(
                WIFI_OFF,
                ORANGE,
                format!("Can’t reach {name}"),
                format!("Your bots keep working on {name}. To see them here, join the same Wi-Fi as {name}, or turn on Tailscale on both."),
            )
        } else {
            // The phone itself has no network: nothing on the computer is wrong.
            style::state(
                WIFI_OFF,
                ORANGE,
                "This phone is offline".to_string(),
                format!("Your bots keep working on {name}. They show up here again once this phone is back on Wi-Fi or mobile data."),
            )
        })
        .child(style::small("try-again", "Try again", true).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
}

/// "MacBook Pro", "MacBook Pro and Studio Mac", "MacBook Pro, Studio Mac and Office PC".
pub fn names(list: &[&str]) -> String {
    match list {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn agent_of(need: &NeedView) -> String {
    match need {
        NeedView::Command { agent, .. } | NeedView::Folder { agent, .. } | NeedView::Message { agent, .. } => agent.clone(),
        NeedView::OnMac { .. } => String::new(),
    }
}

/// A bot's face until portraits come from the computer: its first letter on a fox-dark tile.
pub fn face(name: &str, size: f32) -> Div {
    let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 4.))
        .bg(color(0x2B1E14))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(0xFFC28C))
        .child(letter)
}

fn ask(text: &str) -> Div {
    probe::say(text);
    div().text_size(px(16.5)).line_height(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(color(TEXT)).child(text.to_string())
}

fn heading(text: &str) -> Div {
    probe::say(text);
    div().mt(px(2.)).text_size(px(22.)).line_height(px(28.)).font_weight(FontWeight::BOLD).child(text.to_string())
}

fn why_line(text: &str) -> Div {
    probe::say(text);
    div().text_size(px(14.)).line_height(px(20.)).text_color(color(SOFT)).child(text.to_string())
}

/// The command as it will run, in the UI font (`.cmd`).
fn command_box(call: &str, large: bool) -> Div {
    probe::say_with(|| loomfox_link::visible::shown(call));
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .bg(color(PAGE))
        .border_1()
        .border_color(color(FIELD_EDGE))
        .rounded(px(11.))
        .px(px(if large { 12. } else { 11. }))
        .py(px(if large { 11. } else { 9. }))
        .text_size(px(if large { 15.5 } else { 14.5 }))
        .line_height(px(if large { 22. } else { 20. }))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color(TEXT))
        .child(div().pt(px(2.)).child(icon(TERMINAL).size(px(16.)).text_color(color(DIM))))
        .child(div().flex_1().min_w_0().child(loomfox_link::visible::shown(call)))
}

/// A command whose details can't all be shown on a card, or can't be checked: it is approved
/// only from its page, after reading them. The same rule as the iPhone's.
fn needs_a_look(need: &NeedView) -> bool {
    matches!(need, NeedView::Command { extra, cwd_usual, hash, needs_review, call, .. }
        if *needs_review || loomfox_link::visible::hides_anything(call) || !extra.trim().is_empty() || !cwd_usual || hash.is_empty())
}

/// What else the command does, in full: never shortened, it may be the part that matters.
fn extra_line(extra: &str) -> Div {
    probe::say_with(|| loomfox_link::visible::shown(extra));
    div().text_size(px(14.)).line_height(px(20.)).text_color(color(SOFT)).child(loomfox_link::visible::shown(extra))
}

/// A command request the computer has no record of: nothing to show and nothing to approve.
fn unchecked_line() -> Div {
    extra_line("The computer has no record of what this would run, so it can only be declined.")
}

/// A command that runs outside its own project: the folder in full, hard to miss.
fn outside_warning(cwd: &str) -> Div {
    probe::say("Runs outside its project folder");
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(11.))
        .border_1()
        .border_color(color(ORANGE).opacity(0.6))
        .bg(color(ORANGE).opacity(0.08))
        .child(div().pt(px(2.)).child(icon(TRIANGLE_ALERT).size(px(16.)).text_color(color(ORANGE))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(14.5)).line_height(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(color(ORANGE)).child("Runs outside its project folder"))
                .child(div().text_size(px(14.)).line_height(px(20.)).text_color(color(TEXT)).child(loomfox_link::visible::shown(cwd))),
        )
}

/// A quiet line led by an icon (`.where`).
pub fn tag(data: &'static [u8], text: String) -> Div {
    probe::say(&text);
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.))
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(color(DIM))
        .child(icon(data).size(px(14.)).text_color(color(DIM)))
        .child(text)
}

/// The status pill (`.st`).
pub fn pill(text: &str, tint: u32, data: Option<&'static [u8]>) -> Div {
    probe::say(text);
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(9.))
        .py(px(2.))
        .rounded_full()
        .border_1()
        .border_color(color(tint).opacity(0.5))
        .text_size(px(12.5))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color(tint))
        .children(data.map(|data| icon(data).size(px(12.)).text_color(color(tint))))
        .child(text.to_string())
}

/// The task and its latest steps (`.grp` of `.step`s), oldest first, the newest one current.
fn task_steps(title: &str, steps: &[Step], waiting: bool) -> Div {
    let count = steps.len();
    probe::say(title);
    steps.iter().for_each(|step| probe::say(&step.text));
    div()
        .bg(color(CARD))
        .border_1()
        .border_color(color(CARD_EDGE))
        .rounded(px(14.))
        .px(px(14.))
        .py(px(12.))
        .flex()
        .flex_col()
        .gap(px(9.))
        .child(div().text_size(px(14.5)).line_height(px(20.)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
        .children(steps.iter().rev().enumerate().map(|(ix, step)| {
            let current = waiting && ix + 1 == count;
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .text_size(px(14.5))
                .line_height(px(20.))
                .text_color(color(if current { TEXT } else { SOFT }))
                .when(current, |s| s.font_weight(FontWeight::MEDIUM))
                .child(div().w(px(18.)).flex_none().pt(px(2.)).flex().justify_center().child(icon(if current { CIRCLE_DOT } else { CHECK }).size(px(14.)).text_color(color(if current { ORANGE } else { DIM }))))
                .child(div().flex_1().min_w_0().child(step.text.clone()))
        }))
}

/// A line of what was done (`.done-l`).
fn done_line(text: &str, tint: u32) -> DoneLine {
    DoneLine { text: text.to_string(), tint, data: CHECK, center: false }
}

struct DoneLine {
    text: String,
    tint: u32,
    data: &'static [u8],
    center: bool,
}

impl DoneLine {
    fn icon_data(mut self, data: &'static [u8]) -> Self {
        self.data = data;
        self
    }

    fn justify_center(mut self) -> Self {
        self.center = true;
        self
    }
}

impl IntoElement for DoneLine {
    type Element = Div;

    fn into_element(self) -> Self::Element {
        probe::say(&self.text);
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(self.center, |d| d.justify_center())
            .text_size(px(14.5))
            .line_height(px(20.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color(self.tint))
            .child(icon(self.data).size(px(16.)).text_color(color(self.tint)))
            .child(self.text)
    }
}

fn error_line(text: String) -> AnyElement {
    probe::say(&text);
    div().text_size(px(13.5)).line_height(px(19.)).text_color(color(BAD)).child(text).into_any_element()
}
