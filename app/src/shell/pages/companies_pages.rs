//! Companies mode's pages besides Home: the Needs you inbox (an approval's page is in
//! `approval_detail.rs`), a worker's page
//! (Overview and Budget), the org chart with each worker's live task and a reporting-line
//! picker, Skills, and Workflows. Spend is in `spend.rs`.

use gpui::{AnyElement, Context, Div, FontWeight, div, prelude::*, px};
use loomfox_core::approval::{Approval, Status};
use loomfox_core::fox::GOD;

use crate::shell::templates::companies::{
    InboxFilter, Page, card, error_line, list_row, page_scroll, probed_wide, quiet,
};
use crate::shell::molecules::foxes::{fox_badge, you_avatar};
use crate::shell::pages::onboarding::probed;
use crate::shell::Shell;
use crate::tokens::brand;
use crate::data::CompanyView;
use crate::tokens::theme::Theme;
use crate::ui::tabs::Tabs;

fn title(text: impl Into<String>) -> Div {
    div().text_xl().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

/// "pending" → "Waiting for you", in its color.
fn status_chip(status: Status, theme: &Theme) -> AnyElement {
    let color = match status {
        Status::Approved => brand::success(),
        Status::Declined => theme.destructive,
        Status::ChangesRequested | Status::Snoozed => brand::apricot(),
        Status::Pending => brand::fox_orange(),
    };
    div()
        .flex_none()
        .px_2()
        .py_0p5()
        .rounded_full()
        .text_xs()
        .border_1()
        .border_color(color.opacity(0.5))
        .text_color(color)
        .child(status.label())
        .into_any_element()
}

impl Shell {
    pub(in crate::shell) fn inbox(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let all = self.all_needs(company, now, cx);
        let filter = self.co.inbox;
        let count = |f: InboxFilter| match f {
            InboxFilter::All => all.len(),
            InboxFilter::Decided => company.home.approvals.iter().filter(|item| item.status.decided()).count(),
            InboxFilter::Messages => company.home.mail.len(),
            _ => all.iter().filter(|need| need.filter() == f).count(),
        };
        let tabs = InboxFilter::ALL
            .iter()
            .fold(
                Tabs::new("inbox-tabs", InboxFilter::ALL.iter().position(|f| *f == filter).unwrap_or(0)),
                |tabs, f| tabs.tab(format!("{} {}", f.label(), count(*f))),
            )
            .on_select(cx.listener(|this, ix: &usize, _, cx| {
                this.co.inbox = InboxFilter::ALL[*ix];
                cx.notify();
            }));
        let body = if filter == InboxFilter::Messages {
            self.messages(company, theme, cx)
        } else if filter == InboxFilter::Decided {
            let rows: Vec<AnyElement> = company
                .home
                .approvals
                .iter()
                .filter(|item| item.status.decided())
                .enumerate()
                .map(|(ix, item)| self.decided_row(ix, company, item, theme, cx))
                .collect();
            if rows.is_empty() { quiet("Nothing decided yet.", theme) } else { card(rows, theme) }
        } else {
            let rows: Vec<(String, AnyElement)> = all
                .iter()
                .filter(|need| filter == InboxFilter::All || need.filter() == filter)
                .enumerate()
                .map(|(ix, need)| (need.key(), self.need_row("inbox", ix, company, need, now, theme, cx)))
                .collect();
            if rows.is_empty() && company.profiles.is_empty() {
                self.hire_line("inbox", "Nothing needs you yet", "Your bots ask here when they need you: approvals, questions, reviews.", theme, cx)
            } else if rows.is_empty() {
                quiet("Inbox zero. Nothing waits on you.", theme)
            } else {
                // By filter too: switching tabs never plays as rows coming and going.
                crate::shell::templates::companies::motion_card(&format!("inbox-{}-{filter:?}", company.path.display()), rows, theme, cx)
            }
        };
        page_scroll(
            "inbox-scroll",
            div()
                .flex()
                .flex_col()
                .gap_4()
                .max_w(px(960.0))
                .child(title("Needs you"))
                .when_some(self.co.error.clone(), |this, error| this.child(error_line(error, theme)))
                .children(self.other_globes_waiting(theme, cx))
                .child(probed("inbox-tabs", tabs))
                .child(body),
        )
    }

    /// Mail to you, read and unread, and the task chats' lines, newest first: what workers and
    /// you have said, in one place. Unread mail is marked; answering it is in Needs you.
    fn messages(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::shell::templates::companies::{first_line, mail_about, mail_sender};
        let name_of = |id: &str| {
            if id == GOD { "You".to_string() } else { company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string()) }
        };
        // (when, who, where, what, unread, the message's page)
        let mut lines: Vec<(String, String, String, String, bool, Option<String>)> = Vec::new();
        for (mail, unread) in company.home.mail.iter().map(|mail| (mail, true)).chain(company.home.read_mail.iter().map(|mail| (mail, false))) {
            // An answer to a question you asked on an approval is kept with the approval.
            if crate::shell::pages::reply_page::answers_question(company, mail) {
                continue;
            }
            let place = match &mail.task {
                Some(task) => format!("to you · {task}"),
                None => "to you".to_string(),
            };
            let who = mail_sender(mail);
            let what = crate::shell::pages::reply_page::row_title(company, mail, &who).unwrap_or_else(|| mail_about(mail));
            lines.push((mail.at.clone(), who, place, what, unread, Some(mail.id.clone())));
        }
        for chat in &company.home.chats {
            lines.push((chat.at.clone(), name_of(&chat.by), format!("{} · {}", chat.project, chat.task), first_line(&chat.text), false, None));
        }
        lines.sort_by(|a, b| b.0.cmp(&a.0));
        let now = loomfox_core::time::now_secs();
        if lines.is_empty() {
            return quiet("No messages yet. What bots send you, and what's said on tasks, shows here.", theme);
        }
        let rows: Vec<AnyElement> = lines
            .into_iter()
            .enumerate()
            .map(|(ix, (at, who, place, what, unread, page))| {
                let when = loomfox_core::time::parse_rfc3339(&at).map(|at| crate::shell::pages::approval_detail::clock(at, now)).unwrap_or_default();
                let row = list_row(fox_badge(&who, None, 28.0), &what, &format!("{who} · {place} · {when}"), theme)
                    .when(unread, |this| this.child(div().flex_none().size(px(8.0)).rounded_full().bg(brand::fox_orange())))
                    .w_full();
                let row = match page {
                    // A message opens its page, with what it is about and your reply.
                    Some(id) => div()
                        .id(("inbox-message", ix))
                        .w_full()
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(row)
                        .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Reply(id.clone()), cx)))
                        .into_any_element(),
                    None => row.into_any_element(),
                };
                probed_wide(format!("inbox-message-{ix}"), row)
            })
            .collect();
        card(rows, theme)
    }

    /// Settles run `n`'s memory clash: its version, or the one there now.
    pub(in crate::shell) fn settle_memory(&mut self, n: u32, take_run: bool, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let result = loomfox_core::Company::open(&company)
            .and_then(|view| loomfox_core::dispatch::get(&view, n))
            .ok_or_else(|| format!("Run #{n} is gone."))
            .and_then(|mut run| loomfox_core::dispatch::resolve_conflict(&company, &mut run, take_run));
        self.co.error = result.err();
        self.reload(cx);
        cx.notify();
    }

    fn decided_row(
        &self,
        ix: usize,
        company: &CompanyView,
        item: &Approval,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let who = loomfox_core::approval::requester_words(&item.requested_by)
            .or_else(|| company.profile(&item.requested_by).map(|fox| fox.name.clone()))
            .unwrap_or(item.requested_by.clone());
        let portrait = company.profile(&item.requested_by).and_then(|fox| fox.portrait.clone());
        let when = item
            .decided_at
            .as_deref()
            .and_then(loomfox_core::time::parse_rfc3339)
            .map(|at| crate::shell::pages::approval_detail::clock(at, loomfox_core::time::now_secs()))
            .unwrap_or_default();
        let n = item.n;
        probed_wide(
            format!("inbox-decided-{ix}"),
            div()
                .id(("inbox-decided", ix))
                .w_full()
                .cursor_pointer()
                .hover(|this| this.bg(theme.accent))
                .child(
                    list_row(fox_badge(&who, portrait.as_ref(), 28.0), &item.title, &format!("{who} · {when}"), theme)
                        // Who decided: always you.
                        .child(you_avatar(18.0, theme))
                        .child(status_chip(item.status, theme)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx))),
        )
    }
}
