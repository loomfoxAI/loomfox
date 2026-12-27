//! A bot's mail to you about a task ("OPN-4 is ready for review", from its run on OPN-4) lives
//! with that task, never in the bot's DM: the DM is for talking with the bot outside any task.
//! While it waits in your box it counts on the task's row (and in Needs you and the bell, which
//! read the same box). The task's page shows it in the thread at the time it was sent, as the
//! bot's message with its markdown, and reads it once drawn: out of your box, so the row, Needs you and the bell clear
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

/// Whether a message about task `named` ([`loomfox_core::unread::task_of`]) is about the task
/// with short id `id` and key `key`.
pub(in crate::shell) fn names(named: Option<&str>, id: Option<&str>, key: &str) -> bool {
    named.is_some_and(|task| Some(task) == id || task == key)
}

/// The task `mail` is about: the one it names, else its run's.
pub(in crate::shell) fn task_of(company: &CompanyView, mail: &Mail) -> Option<String> {
    loomfox_core::unread::task_of(mail, |n| company.home.run_tasks.get(&n).cloned())
}

/// Whether `mail` is about `task`.
pub(in crate::shell) fn about(company: &CompanyView, mail: &Mail, task: &TaskRow) -> bool {
    names(task_of(company, mail).as_deref(), task.id.as_deref(), &task.key)
}

/// How many of your waiting messages are about `task`: its row's count.
pub(in crate::shell) fn unread(company: &CompanyView, task: &TaskRow) -> usize {
    company.home.mail.iter().filter(|mail| about(company, mail, task)).count()
}

/// How many of your waiting messages are about a task of the company's: the Tasks count.
pub(in crate::shell) fn unread_in_tasks(company: &CompanyView) -> usize {
    company.home.mail.iter().filter(|mail| company.task_rows().filter_map(|row| row.task.as_ref()).any(|task| about(company, mail, task))).count()
}

impl Shell {
    /// Your messages about task `key` (short id `id`) on `project`'s page: what it read this
    /// visit, then what waits. The thread draws each by its time; the waiting ones are read after
    /// this frame draws them.
    pub(in crate::shell) fn task_mail(&self, company: &CompanyView, project: &str, id: Option<&str>, key: &str, cx: &mut Context<Self>) -> Vec<Mail> {
        let target = (project.to_string(), key.to_string());
        let kept: &[Mail] = if self.task_mail.target.as_ref() == Some(&target) { &self.task_mail.shown } else { &[] };
        let waiting: Vec<&Mail> = company
            .home
            .mail
            .iter()
            .filter(|mail| names(task_of(company, mail).as_deref(), id, key) && !kept.iter().any(|seen| seen.id == mail.id))
            .collect();
        if !waiting.is_empty() {
            let ids: Vec<String> = waiting.iter().map(|mail| mail.id.clone()).collect();
            let target = target.clone();
            let shell = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = shell.update(cx, |this, cx| this.task_mail_read(target, &ids, cx));
            });
        }
        kept.iter().chain(waiting).cloned().collect()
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
    pub(in crate::shell) fn task_mail_row(&self, company: &CompanyView, mail: &Mail, n: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let bot = Self::mail_bot(company, mail);
        let who = bot.map(|bot| bot.name.clone()).unwrap_or_else(|| mail.from_name.clone());
        let face = match bot {
            Some(bot) => self.bot_link(format!("tp-mail-face-{n}"), &bot.id, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&bot.name, bot.portrait.as_ref(), 24.0), cx),
            None => crate::shell::molecules::foxes::fox_avatar(&who, None, 24.0),
        };
        let name = match bot {
            Some(bot) => self.bot_link(format!("tp-mail-name-{n}"), &bot.id, LinkLook::Name, t!("mail.wrote", name = bot.name).into_owned(), cx),
            None => div().child(t!("mail.wrote", name = who).into_owned()).into_any_element(),
        };
        let when = loomfox_core::time::parse_rfc3339(&mail.at).map(|at| clock(at, now));
        let head = ai::message_head_by(face, name, None, None, when);
        let subject = mail.subject.trim();
        let body = mail.body.trim();
        // The subject leads unless the body opens with it.
        let lead = (!subject.is_empty() && !body.starts_with(subject)).then(|| div().font_weight(FontWeight::SEMIBOLD).child(subject.to_string()));
        let text = self.chat_text(&format!("tp-mail-{}", mail.id), body, Some(company), theme, cx);
        let id = mail.id.clone();
        let reply = probed(
            format!("tp-mail-reply-{n}"),
            div().flex().child(
                Button::new(("tp-mail-reply", n), if mail.answered { t!("mail.reply_again").to_string() } else { t!("mail.reply").to_string() })
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Reply(id.clone()), cx))),
            ),
        );
        let parts = vec![ai::answer(div().flex().flex_col().gap_2().children(lead).child(text).into_any_element()), reply];
        // The message is the thread's row itself (named tp-mail-{n}), so it spans the column as a
        // turn does and its time lines up with theirs.
        self.bot_message(&format!("tp-mail-{n}"), head, parts)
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
            about: None,
            answered: false,
            at: "2026-12-13T02:25:16Z".into(),
            file: Default::default(),
            verified: true,
            origin: None,
        }
    }

    #[test]
    fn a_message_belongs_to_the_task_it_names_by_id_or_key() {
        let named = |mail: &Mail| loomfox_core::unread::task_of(mail, |_| None);
        assert!(names(named(&mail("m1", Some("OPN-4"))).as_deref(), Some("OPN-4"), "4"));
        assert!(names(named(&mail("m1", Some("4"))).as_deref(), Some("OPN-4"), "4"));
        assert!(!names(named(&mail("m1", Some("OPN-5"))).as_deref(), Some("OPN-4"), "4"));
        assert!(!names(named(&mail("m1", None)).as_deref(), Some("OPN-4"), "4"), "mail about no task is no task's");
    }
}
