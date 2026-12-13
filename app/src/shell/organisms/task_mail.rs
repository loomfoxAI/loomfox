//! A bot's mail to you about a task ("OPN-4 is ready for review", from its run on OPN-4) lives
//! with that task, never in the bot's DM: the DM is for talking with the bot outside any task.
//! While it waits in your box it counts on the task's row (and in Needs you and the bell, which
//! read the same box). The task's page shows it under the thread, as the bot's message with its
//! markdown, and reads it once drawn: out of your box, so the row, Needs you and the bell clear
//! together. It stays on the page for the rest of the visit.

use gpui::{AnyElement, Context, FontWeight, div, prelude::*};
use loomfox_core::mail::Mail;

use crate::data::{CompanyView, TaskRow};
use crate::shell::Shell;
use crate::shell::molecules::foxes::LinkLook;
use crate::shell::organisms::ai::trace as ai;
use crate::shell::pages::approval_detail::clock;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::Page;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// The task page's messages read this visit, kept on the page until it shows another task.
#[derive(Default)]
pub(in crate::shell) struct TaskMailUi {
    /// The task they are about: its project id and key.
    pub target: Option<(String, String)>,
    pub shown: Vec<Mail>,
}

/// Whether `mail` is about the task with short id `id` and key `key` (its `task` names either).
pub(in crate::shell) fn about(mail: &Mail, id: Option<&str>, key: &str) -> bool {
    mail.task.as_deref().is_some_and(|task| Some(task) == id || task == key)
}

/// How many of your waiting messages are about `task`: its row's count.
pub(in crate::shell) fn unread(company: &CompanyView, task: &TaskRow) -> usize {
    company.home.mail.iter().filter(|mail| about(mail, task.id.as_deref(), &task.key)).count()
}

impl Shell {
    /// Your messages about the task page's task: what it read this visit, then what waits. The
    /// waiting ones are read after this frame draws them.
    pub(in crate::shell) fn task_mail_rows(&self, company: &CompanyView, project: &str, task: &TaskRow, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let target = (project.to_string(), task.key.clone());
        let kept: &[Mail] = if self.task_mail.target.as_ref() == Some(&target) { &self.task_mail.shown } else { &[] };
        let waiting: Vec<&Mail> =
            company.home.mail.iter().filter(|mail| about(mail, task.id.as_deref(), &task.key) && !kept.iter().any(|seen| seen.id == mail.id)).collect();
        if !waiting.is_empty() {
            let ids: Vec<String> = waiting.iter().map(|mail| mail.id.clone()).collect();
            let target = target.clone();
            let shell = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = shell.update(cx, |this, cx| this.task_mail_read(target, &ids, cx));
            });
        }
        kept.iter().chain(waiting).enumerate().map(|(n, mail)| self.task_mail_row(company, mail, n, theme, cx)).collect()
    }

    /// Reads messages `ids` (drawn on `target`'s page) and keeps them there for the visit; the
    /// views follow at once, the next load reads the same from the files.
    fn task_mail_read(&mut self, target: (String, String), ids: &[String], cx: &mut Context<Self>) {
        if self.task_mail.target.as_ref() != Some(&target) {
            self.task_mail = TaskMailUi { target: Some(target), shown: Vec::new() };
        }
        let Some(view) = self.companies.get_mut(self.company) else { return };
        let mut read = Vec::new();
        for id in ids {
            let Some(mail) = view.home.mail.iter().find(|mail| mail.id == *id) else { continue };
            // Gone from new/ already (Needs you read it first): it was still seen here.
            let moved = loomfox_core::mail::mark_read(mail).unwrap_or_else(|| mail.clone());
            read.push(moved);
        }
        view.home.mail.retain(|mail| !ids.contains(&mail.id));
        for mail in &read {
            view.home.read_mail.retain(|known| known.id != mail.id);
            view.home.read_mail.insert(0, mail.clone());
        }
        self.task_mail.shown.extend(read);
        cx.notify();
    }

    /// One message: the bot's Message (who, when), its subject, the body as markdown, and Reply,
    /// which answers it on its page (to the task's run, else the bot's box).
    fn task_mail_row(&self, company: &CompanyView, mail: &Mail, n: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let bot = Self::mail_bot(company, mail);
        let who = bot.map(|bot| bot.name.clone()).unwrap_or_else(|| mail.from_name.clone());
        let face = match bot {
            Some(bot) => self.bot_link(format!("tp-mail-face-{n}"), &bot.id, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&bot.name, bot.portrait.as_ref(), 24.0), cx),
            None => crate::shell::molecules::foxes::fox_avatar(&who, None, 24.0),
        };
        let name = match bot {
            Some(bot) => self.bot_link(format!("tp-mail-name-{n}"), &bot.id, LinkLook::Name, format!("{} wrote to you", bot.name), cx),
            None => div().child(format!("{who} wrote to you")).into_any_element(),
        };
        let when = loomfox_core::time::parse_rfc3339(&mail.at).map(|at| clock(at, now));
        let head = ai::message_head(face, name, None, when, &self.mono);
        let subject = mail.subject.trim();
        let body = mail.body.trim();
        // The subject leads unless the body opens with it.
        let lead = (!subject.is_empty() && !body.starts_with(subject)).then(|| div().font_weight(FontWeight::SEMIBOLD).child(subject.to_string()));
        let text = self.chat_text(&format!("tp-mail-{}", mail.id), body, Some(company), theme, cx);
        let id = mail.id.clone();
        let reply = probed(
            format!("tp-mail-reply-{n}"),
            div().flex().child(
                Button::new(("tp-mail-reply", n), if mail.answered { "Reply again" } else { "Reply" })
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Reply(id.clone()), cx))),
            ),
        );
        let parts = vec![ai::answer(div().flex().flex_col().gap_2().children(lead).child(text).into_any_element()), reply];
        probed(format!("tp-mail-{n}"), self.bot_message(&format!("tp-mail-msg-{n}"), head, parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(id: &str, task: Option<&str>) -> Mail {
        Mail {
            id: id.into(),
            from: "dispatch:14".into(),
            from_name: "Mira".into(),
            to: "GOD".into(),
            kind: loomfox_core::mail::Kind::Done,
            subject: "OPN-4 is ready for review".into(),
            body: "Ranked.".into(),
            reply_to: None,
            task: task.map(str::to_string),
            interrupt: false,
            answered: false,
            at: "2026-12-13T02:25:16Z".into(),
            file: Default::default(),
        }
    }

    #[test]
    fn a_message_belongs_to_the_task_it_names_by_id_or_key() {
        assert!(about(&mail("m1", Some("OPN-4")), Some("OPN-4"), "4"));
        assert!(about(&mail("m1", Some("4")), Some("OPN-4"), "4"));
        assert!(!about(&mail("m1", Some("OPN-5")), Some("OPN-4"), "4"));
        assert!(!about(&mail("m1", None), Some("OPN-4"), "4"), "mail about no task is no task's");
    }
}
