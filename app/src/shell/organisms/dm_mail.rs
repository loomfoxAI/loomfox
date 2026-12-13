//! A bot's mail to you in its DM. Everything it sent you shows there, at the time it came,
//! task-scoped mail included ("OPN-4 is ready for review", from its run on OPN-4), with a line
//! under it that opens the task. What the Direct row counts is what the DM shows: its waiting
//! mail ([`loomfox_core::unread::waiting_mail`]). Showing it reads it, which moves it out of
//! your box, so the row, Needs you and the bell clear together. A reply to a task's message goes
//! where Needs you's reply goes: to the task's run, else the bot's box
//! ([`loomfox_core::decided::reply_from_you`]).

use gpui::{AnyElement, Context, Focusable, FontWeight, div, prelude::*, px};
use loomfox_core::mail::Mail;
use loomfox_core::workflow_chat::{self, Turn};

use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::molecules::foxes::LinkLook;
use crate::shell::organisms::ai::trace as ai;
use crate::shell::pages::approval_detail::clock;
use crate::shell::pages::onboarding::probed;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// One row of a DM, in time order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum DmRow {
    /// Turn `n` of the conversation.
    Turn(usize),
    /// Mail `n` the bot sent you.
    Mail(usize),
}

/// The DM's rows by time: the conversation's turns in their order, each mail where it came. A
/// bot turn that is the copy a reply kept of a mail ([`loomfox_core::decided::reply_from_you`]
/// writes the message into the DM before your reply) is left out: the mail shows, with its task.
pub(in crate::shell) fn dm_rows(turns: &[Turn], mails: &[Mail], fox: &str) -> Vec<DmRow> {
    let at = |ts: &str| loomfox_core::time::parse_rfc3339(ts).unwrap_or(0);
    let copy = |turn: &Turn| turn.by == fox && mails.iter().any(|mail| mail.body.trim() == turn.text.trim());
    let mut order: Vec<(u64, usize)> = mails.iter().enumerate().map(|(n, mail)| (at(&mail.at), n)).collect();
    order.sort_unstable();
    let mut order = order.into_iter().peekable();
    let mut rows = Vec::new();
    for (ix, turn) in turns.iter().enumerate() {
        let when = at(&turn.ts);
        while let Some((_, n)) = order.next_if(|(came, _)| *came <= when) {
            rows.push(DmRow::Mail(n));
        }
        if !copy(turn) {
            rows.push(DmRow::Turn(ix));
        }
    }
    rows.extend(order.map(|(_, n)| DmRow::Mail(n)));
    rows
}

/// Reads the waiting ones of `mails` (moves them out of your box) and keeps their new place;
/// the ids read. Call it for mail the DM has drawn, and only that.
pub(in crate::shell) fn read_shown(mails: &mut [Mail]) -> Vec<String> {
    let mut read = Vec::new();
    for mail in mails.iter_mut() {
        if let Some(moved) = loomfox_core::mail::mark_read(mail) {
            read.push(moved.id.clone());
            *mail = moved;
        }
    }
    read
}

/// "in OPN-4": the task a message is about, by its short id.
pub(in crate::shell) fn task_words(company: &CompanyView, mail: &Mail) -> Option<(String, Option<(String, String)>)> {
    let context = crate::shell::pages::reply_page::mail_context(company, mail);
    match context.task {
        Some((project, _, task)) => Some((task.id.clone().unwrap_or_else(|| task.key.clone()), Some((project.to_string(), task.key.clone())))),
        None => mail.task.clone().map(|id| (id, None)),
    }
}

impl Shell {
    /// Everything the DM's bot sent you, from the files (when the DM opens).
    pub(in crate::shell) fn direct_mail_load(&mut self, path: &std::path::Path, fox: &str) {
        self.direct.mails = loomfox_core::Company::open(path).map(|company| loomfox_core::unread::mail_from(&company, fox)).unwrap_or_default();
    }

    /// While a bot's DM is shown: what it sent you since it opened joins it, and what it shows
    /// is read (out of your box: off the Direct row, Needs you and the bell at once).
    pub(in crate::shell) fn direct_mail_sync(&mut self, cx: &mut Context<Self>) {
        let crate::shell::templates::companies::Page::Direct(fox) = self.co.page.clone() else { return };
        if self.direct.fox != fox {
            return;
        }
        if let Some(company) = self.current_company() {
            let came: Vec<Mail> = company
                .home
                .mail
                .iter()
                .filter(|mail| !self.direct.mails.iter().any(|known| known.id == mail.id))
                .filter(|mail| Self::mail_bot(company, mail).is_some_and(|bot| bot.id == fox))
                .cloned()
                .collect();
            self.direct.mails.extend(came);
        }
        let read = read_shown(&mut self.direct.mails);
        if read.is_empty() {
            return;
        }
        // The views follow at once; the next load reads the same from the files.
        let key = loomfox_core::unread::direct_key(&fox);
        let moved: Vec<Mail> = self.direct.mails.iter().filter(|mail| read.contains(&mail.id)).cloned().collect();
        if let Some(view) = self.companies.get_mut(self.company) {
            view.home.mail.retain(|mail| !read.contains(&mail.id));
            for mail in moved {
                view.home.read_mail.retain(|known| known.id != mail.id);
                view.home.read_mail.insert(0, mail);
            }
            if let Some(ids) = view.waiting_mail.get_mut(&key) {
                ids.retain(|id| !read.contains(id));
            }
        }
        cx.notify();
    }

    /// The message the box answers, when it answers one: a task's message (its reply goes to the
    /// task's run), picked with Reply or, when it is the newest thing the bot said, by itself.
    pub(in crate::shell) fn direct_reply_target(&self) -> Option<&Mail> {
        let id = self.direct.reply_to.as_deref()?;
        self.direct.mails.iter().find(|mail| mail.id == id)
    }

    /// When the DM opens: the box answers the bot's newest message if it is a task's, still
    /// unanswered, and nothing it said came after.
    pub(in crate::shell) fn direct_pick_reply(&mut self) {
        let fox = self.direct.fox.clone();
        let rows = dm_rows(&self.direct.turns, &self.direct.mails, &fox);
        let newest = rows.iter().rev().find(|row| match row {
            DmRow::Turn(ix) => !self.direct.turns[*ix].yours(),
            DmRow::Mail(_) => true,
        });
        self.direct.reply_to = match newest {
            Some(DmRow::Mail(n)) => self.direct.mails.get(*n).filter(|mail| mail.task.is_some() && !mail.answered).map(|mail| mail.id.clone()),
            _ => None,
        };
    }

    /// Sends what's in the box as your reply to message `id`, as Needs you sends it: to the
    /// task's run while it runs, else to the bot's box. It is kept in the DM.
    pub(in crate::shell) fn direct_send_reply(&mut self, id: &str, text: String, held: &[std::path::PathBuf], cx: &mut Context<Self>) -> bool {
        let Some(company) = self.current_company() else { return false };
        let path = company.path.clone();
        let fox = self.direct.fox.clone();
        let folder = workflow_chat::files_dir(&path, &fox);
        let saved = match crate::shell::molecules::attachments::attach_into(&folder, held) {
            Ok(names) => names.into_iter().map(|name| folder.join(name)).collect::<Vec<_>>(),
            Err(error) => {
                self.direct.error = Some(error);
                cx.notify();
                return false;
            },
        };
        let sent = loomfox_core::Company::open(&path)
            .ok_or_else(|| "The company is gone.".to_string())
            .and_then(|company| loomfox_core::decided::reply_from_you(&company, id, &text, &saved, &crate::shell::live_session_files()).map(|reach| (company, reach)));
        match sent {
            Ok((company, reach)) => {
                self.direct.error = None;
                self.direct.reached = None;
                if let Some(mail) = self.direct.mails.iter_mut().find(|mail| mail.id == id) {
                    mail.answered = true;
                }
                self.direct.reply_to = None;
                // The reply is in the DM now (and the message before it, as its copy).
                self.direct.turns = workflow_chat::turns(&path, &fox);
                self.direct.scroll.yours();
                self.reach_bot(company, reach, cx, |this, words, _| {
                    this.direct.reached = Some(words);
                });
                true
            },
            Err(error) => {
                self.direct.error = Some(error);
                cx.notify();
                false
            },
        }
    }

    /// Mail `n` of the DM with `bot`: the bot's Message (its subject, then the body as
    /// markdown), "in OPN-4 · Open task" under it when it is about a task, and Reply.
    pub(in crate::shell) fn dm_mail_row(&self, company: &CompanyView, bot: &FoxView, n: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mail = &self.direct.mails[n];
        let now = loomfox_core::time::now_secs();
        let key = format!("dm-m{n}");
        let face = self.bot_link(format!("dm-mail-face-{n}"), &bot.id, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&bot.name, bot.portrait.as_ref(), 24.0), cx);
        let name = self.bot_link(format!("dm-mail-name-{n}"), &bot.id, LinkLook::Name, bot.name.clone(), cx);
        let role = bot.role.as_deref().map(crate::shell::organisms::workflow_chat::role_label);
        let when = loomfox_core::time::parse_rfc3339(&mail.at).map(|at| clock(at, now));
        let head = ai::message_head(face, name, role, when, &self.mono);
        let subject = mail.subject.trim();
        let body = mail.body.trim();
        // The subject leads unless the body already opens with it.
        let lead = (!subject.is_empty() && !body.starts_with(subject)).then(|| div().font_weight(FontWeight::SEMIBOLD).child(subject.to_string()));
        let text = self.chat_text(&format!("mail-{}", mail.id), body, Some(company), theme, cx);
        let mut parts = vec![ai::answer(div().flex().flex_col().gap_2().children(lead).child(text).into_any_element())];
        if let Some((id, open)) = task_words(company, mail) {
            let mut line = div().flex().items_center().gap(px(6.0)).text_xs().text_color(theme.muted_foreground).child(format!("in {id}"));
            if let Some((project, task)) = open {
                line = line.child("·").child(probed(
                    format!("dm-mail-task-{n}"),
                    div()
                        .id(("dm-mail-task", n))
                        .cursor_pointer()
                        .text_color(theme.foreground)
                        .hover(|this| this.underline())
                        .child("Open task")
                        .on_click(cx.listener(move |this, _, window, cx| this.open_task_page(&project, &task, window, cx))),
                ));
            }
            parts.push(probed(format!("dm-mail-in-{n}"), line));
        }
        let replying = self.direct.reply_to.as_deref() == Some(mail.id.as_str());
        if !replying {
            let id = mail.id.clone();
            let label = if mail.answered { "Reply again" } else { "Reply" };
            parts.push(probed(
                format!("dm-mail-reply-{n}"),
                div().flex().child(Button::new(("dm-mail-reply", n), label).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.direct.reply_to = Some(id.clone());
                        window.focus(&this.direct.input.text.focus_handle(cx), cx);
                        cx.notify();
                    },
                ))),
            ));
        }
        probed(format!("dm-mail-{n}"), self.bot_message(&key, head, parts))
    }

    /// The box's line when it answers a task's message: "Sends to Mira in OPN-4", and Cancel,
    /// which writes to the bot here instead.
    pub(in crate::shell) fn direct_reply_line(&self, bot: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mail = self.direct_reply_target()?;
        let company = self.current_company()?;
        let task = task_words(company, mail).map(|(id, _)| format!(" in {id}")).unwrap_or_default();
        let who = crate::shell::molecules::composer::who_line(
            vec![crate::shell::molecules::foxes::fox_avatar(&bot.name, bot.portrait.as_ref(), 18.0)],
            format!("Sends to {}{task}", bot.name),
            theme,
        );
        let here = probed(
            "dm-reply-cancel",
            div()
                .id("dm-reply-cancel")
                .flex_none()
                .text_size(px(12.5))
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|this| this.text_color(theme.foreground))
                .child("Cancel")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.direct.reply_to = None;
                    cx.notify();
                })),
        );
        Some(probed("dm-reply-to", div().flex().items_center().gap_3().min_w_0().child(who).child(here)).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(ts: &str, by: &str, text: &str) -> Turn {
        Turn { ts: ts.into(), by: by.into(), text: text.into(), ..Default::default() }
    }

    fn mail(id: &str, at: &str, body: &str) -> Mail {
        Mail {
            id: id.into(),
            from: "dispatch:14".into(),
            from_name: "Mira".into(),
            to: "GOD".into(),
            kind: loomfox_core::mail::Kind::Message,
            subject: "OPN-4 is ready for review".into(),
            body: body.into(),
            reply_to: None,
            task: Some("OPN-4".into()),
            interrupt: false,
            answered: false,
            at: at.into(),
            file: Default::default(),
        }
    }

    #[test]
    fn mail_shows_at_its_time_and_its_kept_copy_does_not() {
        let turns = vec![
            turn("2026-12-13T02:00:00Z", "GOD", "how is it going?"),
            turn("2026-12-13T02:01:00Z", "mira", "fine"),
            // A reply from Needs you keeps the message, then yours, at reply time.
            turn("2026-12-13T03:00:00Z", "mira", "Ranked. **Ready.**"),
            turn("2026-12-13T03:00:01Z", "GOD", "merging"),
        ];
        let mails = vec![mail("m2", "2026-12-13T04:00:00Z", "later"), mail("m1", "2026-12-13T02:25:16Z", "Ranked. **Ready.**\n")];
        assert_eq!(dm_rows(&turns, &mails, "mira"), [DmRow::Turn(0), DmRow::Turn(1), DmRow::Mail(1), DmRow::Turn(3), DmRow::Mail(0)]);
        // Nothing but mail: all of it shows.
        assert_eq!(dm_rows(&[], &mails, "mira"), [DmRow::Mail(1), DmRow::Mail(0)]);
    }

    #[test]
    fn only_what_waits_is_read_and_it_keeps_its_new_place() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let new = |subject: &str| {
            loomfox_core::mail::post(company, &loomfox_core::mail::Mailbox::God, loomfox_core::mail::NewMail {
                from: "dispatch:14".into(),
                from_name: "Mira".into(),
                to: "GOD".into(),
                kind: loomfox_core::mail::Kind::Message,
                subject: subject.into(),
                body: "body".into(),
                reply_to: None,
                task: Some("OPN-4".into()),
                interrupt: false,
            })
            .unwrap()
        };
        let (first, second) = (new("one"), new("two"));
        let already = loomfox_core::mail::mark_read(&first).unwrap();
        let mut shown = vec![already, second.clone()];
        assert_eq!(read_shown(&mut shown), vec![second.id.clone()]);
        assert!(loomfox_core::mail::waiting(company, &loomfox_core::mail::Mailbox::God).is_empty());
        assert!(shown.iter().all(|mail| mail.file.parent().and_then(|dir| dir.file_name()).is_some_and(|name| name == "cur")));
        // Again: nothing more to read.
        assert!(read_shown(&mut shown).is_empty());
    }
}
