//! A task touched in a DM or a channel opens at the right of the chat, as the workflow draft
//! and a hire proposal's Details do there, instead of leaving the conversation. Its Open task
//! goes to the task's own page. Anywhere else a task link still opens that page.

use gpui::{AnyElement, Context, Window};

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::pages::tasks_page::{Item, PanelPlace, items};
use crate::shell::templates::companies::Page;
use crate::tokens::theme::Theme;

/// The company's task `reference` names in `project` (any project when `None`): its short id
/// (OPN-4) or its key. Returns its project and key.
fn find(company: &CompanyView, project: Option<&str>, reference: &str) -> Option<(String, String)> {
    let now = loomfox_core::time::now_secs();
    items(company, now)
        .into_iter()
        .filter(|item| project.is_none_or(|project| item.project == project))
        .find(|item| item.task.id.as_deref() == Some(reference) || item.task.key == reference)
        .map(|item| (item.project.to_string(), item.task.key.clone()))
}

impl Shell {
    /// A DM, a channel or your notes: the pages where a task opens beside the chat.
    pub(in crate::shell) fn in_chat(&self) -> bool {
        matches!(self.co.page, Page::Channel(_) | Page::Direct(_) | Page::Notes)
    }

    /// The task `reference` (short id or key) in `project` (any when `None`): beside the chat
    /// on a chat page, its own page anywhere else. Touching the task already open closes it.
    pub(in crate::shell) fn chat_task(&mut self, project: Option<&str>, reference: &str, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.current_company().and_then(|company| find(company, project, reference));
        let Some(pick) = found else {
            // Not listed yet (just made, the company not reloaded): its page finds it.
            match project {
                Some(project) => self.open_task_by_ref(project, reference, window, cx),
                None => self.open_task_id(reference, window, cx),
            }
            return;
        };
        if !self.in_chat() {
            self.open_task_page(&pick.0, &pick.1, window, cx);
            return;
        }
        self.ch.task_preview = (self.ch.task_preview.as_ref() != Some(&pick)).then_some(pick);
        self.ch.task_menu = false;
        self.ch.task_draft = None;
        // One thing at the right at a time.
        self.ch.thread = None;
        self.ch.proposal = None;
        self.direct.side = None;
        cx.notify();
    }

    /// The task open beside the chat, if it is still the company's.
    pub(in crate::shell) fn chat_task_panel(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (project, key) = self.ch.task_preview.as_ref()?;
        let now = loomfox_core::time::now_secs();
        let all = items(company, now);
        let item: &Item = all.iter().find(|item| item.project == project && &item.task.key == key)?;
        Some(self.task_preview(PanelPlace::Chat, company, item, now, theme, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use loomfox_core::channel::{self, Post};
    use loomfox_core::fox::GOD;
    use loomfox_core::task::{self, NewTask};
    use std::path::PathBuf;

    /// A company with Nadia and Theo, a folder project, Theo's OPN-1 and OPN-2, and two
    /// channels with no members (posts there go to both bots): #general, where Theo said he
    /// made OPN-1 and Nadia answered in its thread, and #random.
    fn root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/opn");
        let folder = company.join("projects/forge");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
        for (id, name) in [("nadia", "Nadia"), ("theo", "Theo")] {
            std::fs::create_dir_all(company.join(format!("foxes/{id}/memories"))).unwrap();
            std::fs::write(company.join(format!("foxes/{id}/fox.toml")), format!("name = \"{name}\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n")).unwrap();
        }
        std::fs::write(folder.join("project.toml"), "name = \"forge\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(folder);
        let by = Some(GOD.to_string());
        for title in ["Write the release checklist", "Tidy the docs"] {
            task::create(&project, &NewTask { title: title.into(), body: "What it needs.".into(), fox: Some("theo".into()), by: by.clone(), ..NewTask::default() }).unwrap();
        }
        let general = channel::create(&company, &channel::NewChannel { name: "general".into(), ..Default::default() }).unwrap();
        channel::create(&company, &channel::NewChannel { name: "random".into(), ..Default::default() }).unwrap();
        let post = Post { id: "p1".into(), ts: "2026-12-21T09:00:00Z".into(), by: "theo".into(), by_name: "Theo".into(), text: "On it. I made OPN-1.".into(), ..Post::default() };
        let reply = Post { id: "p2".into(), ts: "2026-12-21T09:05:00Z".into(), by: "nadia".into(), by_name: "Nadia".into(), text: "Thanks.".into(), thread: Some("p1".into()), ..Post::default() };
        let lines = [&post, &reply].map(|post| serde_json::to_string(post).unwrap()).join("\n");
        std::fs::write(general.messages_file(), format!("{lines}\n")).unwrap();
        (dir, root)
    }

    fn open(cx: &mut TestAppContext, root: PathBuf) -> (gpui::Entity<Shell>, &mut VisualTestContext) {
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
            shell.open_channel("general", cx);
        });
        cx.run_until_parked();
        (shell, cx)
    }

    fn click(cx: &mut VisualTestContext, name: &'static str) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn shown(cx: &mut VisualTestContext, name: &'static str) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(name).is_some()
    }

    fn page(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> (Page, Option<String>) {
        shell.read_with(cx, |shell, _| (shell.co.page.clone(), shell.tp.target.as_ref().map(|(_, key)| key.clone())))
    }

    /// A channel's task card opens the task at the right, the channel still shown; its Open
    /// task goes to the task's page.
    #[gpui::test]
    fn a_task_card_in_a_channel_opens_beside_it_and_open_task_goes_to_its_page(cx: &mut TestAppContext) {
        let (_dir, root) = root();
        let (shell, cx) = open(cx, root);
        assert!(!shown(cx, "chat-task"), "nothing touched, no panel");
        click(cx, "ch-task-open-0-0");
        assert_eq!(page(&shell, cx).0, Page::Channel("general".into()), "the chat stays");
        let panel = cx.debug_bounds("chat-task").expect("the task beside the channel");
        let post = cx.debug_bounds("ch-replies-0").expect("the post's replies");
        assert!(post.right() <= panel.left(), "beside the stream, not over it: {post:?} {panel:?}");
        for part in ["chat-task-title", "chat-task-open", "chat-task-move", "chat-task-about", "chat-task-close"] {
            assert!(shown(cx, part), "{part} shown");
        }
        // Touching it again closes it; once more opens it.
        click(cx, "ch-task-open-0-0");
        assert!(!shown(cx, "chat-task"), "the same task again closes it");
        click(cx, "ch-task-open-0-0");
        click(cx, "chat-task-open");
        assert_eq!(page(&shell, cx), (Page::Task, Some("1".into())), "Open task opens its page");
    }

    /// Close closes it; a thread, or another channel, takes its place.
    #[gpui::test]
    fn close_a_thread_or_another_channel_put_it_away(cx: &mut TestAppContext) {
        let (_dir, root) = root();
        let (shell, cx) = open(cx, root);
        click(cx, "ch-task-open-0-0");
        click(cx, "chat-task-close");
        assert!(!shown(cx, "chat-task"), "Close closes it");
        click(cx, "ch-task-open-0-0");
        // The probe spans the row; the words are at its start.
        let replies = cx.debug_bounds("ch-replies-0").expect("its replies");
        cx.simulate_click(replies.origin + gpui::point(gpui::px(8.0), replies.size.height / 2.0), Modifiers::default());
        assert!(!shown(cx, "chat-task"), "a thread takes the right");
        assert!(shell.read_with(cx, |shell, _| shell.ch.thread.is_some()));
        // And the task, opened again, takes it from the thread.
        click(cx, "ch-task-open-0-0");
        assert!(shell.read_with(cx, |shell, _| shell.ch.thread.is_none()), "one thing at the right");
        assert!(shown(cx, "chat-task"));
        shell.update_in(cx, |shell, _, cx| shell.open_channel("random", cx));
        assert!(!shown(cx, "chat-task"), "another channel opens without it");
    }

    /// In a DM the task opens beside the conversation too; anywhere else a task link still
    /// opens the task's page.
    #[gpui::test]
    fn a_dm_opens_it_beside_the_chat_and_other_pages_open_the_page(cx: &mut TestAppContext) {
        let (_dir, root) = root();
        let (shell, cx) = open(cx, root);
        shell.update_in(cx, |shell, window, cx| {
            shell.open_direct("theo".into(), cx);
            shell.chat_task(None, "OPN-2", window, cx);
        });
        assert_eq!(page(&shell, cx).0, Page::Direct("theo".into()));
        assert!(shown(cx, "chat-task"), "beside the DM");
        assert!(shown(cx, "chat-task-title"));
        // An acted card's Open names the project and the task's id.
        shell.update_in(cx, |shell, window, cx| shell.chat_task(Some("forge"), "OPN-1", window, cx));
        assert_eq!(shell.read_with(cx, |shell, _| shell.ch.task_preview.clone()), Some(("forge".into(), "1".into())), "the other task, in its place");
        shell.update_in(cx, |shell, window, cx| {
            shell.go(Page::Tasks, cx);
            shell.chat_task(None, "OPN-2", window, cx);
        });
        assert_eq!(page(&shell, cx), (Page::Task, Some("2".into())), "outside a chat, its page");
    }
}
