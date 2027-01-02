//! "Use this frame": marks one frame of the shown page as the one to use. That is all it does:
//! the page's other frames stay on the canvas, no task is made, and Export starts with it.

use gpui::Context;
use loomfox_core::design::{Author, VersionState, records};

use crate::shell::Shell;

impl Shell {
    /// Marks frame `version` of the shown page as the one to use, in place of any before.
    pub(in crate::shell) fn ds_choose(&mut self, version: &str, cx: &mut Context<Self>) {
        let Some((company, view, page)) = self.ds_on_canvas(cx) else { return };
        let Some(found) = page.version(version).filter(|found| found.state == VersionState::Ready) else { return };
        let (path, made, page, label) = (company.path.clone(), view.design.clone(), page.id.clone(), found.label.clone());
        match records::pick(&path, &made, &page, version, Author::Person(loomfox_core::fox::GOD.into()), None) {
            Ok(_) => self.ds_toast(&t!("ds.chosen_now", frame = label), cx),
            Err(why) => self.ds_toast(&why, cx),
        }
        self.reload(cx);
        cx.notify();
    }
}
