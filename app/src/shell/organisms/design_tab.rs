//! Code mode's Design tab: one of the company's designs, open beside the row's terminals.
//!
//! The tab draws the design's own view, the one Companies › Designs opens (pages, versions,
//! the ask box, comments, Use), so both modes show one thing. Like every Code tab it is cached:
//! it is drawn again when what it shows changes ([`Shell::design_stamp`]), not each time the
//! Shell is, which a printing terminal makes it be.

use std::path::{Path, PathBuf};

use gpui::{App, Context, Entity, FocusHandle, Focusable, IntoElement, Render, Subscription, WeakEntity, Window, div, prelude::*};

use crate::shell::Shell;
use crate::tokens::theme::ActiveTheme;

pub struct DesignTab {
    shell: WeakEntity<Shell>,
    /// The company the design is in.
    company: PathBuf,
    /// The design's id, its folder under `designs/`.
    design: String,
    /// Its name as last read, for the tab strip.
    name: String,
    /// What was shown when last drawn ([`Shell::design_stamp`]).
    stamp: u64,
    focus: FocusHandle,
    _shell: Subscription,
}

impl DesignTab {
    pub fn new(shell: &Entity<Shell>, company: PathBuf, design: String, name: String, cx: &mut Context<Self>) -> Self {
        let _shell = cx.observe(shell, |tab, shell, cx| {
            let stamp = shell.read(cx).design_stamp(cx.entity_id());
            if stamp != tab.stamp {
                tab.stamp = stamp;
                cx.notify();
            }
        });
        // Made while the Shell is busy (it opens the tab), so not read now: the first draw is
        // a full one anyway.
        Self { shell: shell.downgrade(), company, design, name, stamp: 0, focus: cx.focus_handle(), _shell }
    }

    pub fn design(&self) -> &str {
        &self.design
    }

    pub fn company(&self) -> &Path {
        &self.company
    }

    pub fn title(&self) -> String {
        self.name.clone()
    }

    /// Takes the design's name as read now (a bot may have renamed it): whether it changed.
    pub fn rename(&mut self, name: &str) -> bool {
        if self.name == name {
            return false;
        }
        self.name = name.to_string();
        true
    }
}

impl Focusable for DesignTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DesignTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("DesignTab");
        let theme = cx.theme().clone();
        let me = cx.entity_id();
        let (company, design) = (self.company.clone(), self.design.clone());
        // Drawn after the Shell's own draw has returned, so the Shell is free to lend.
        let body = self
            .shell
            .update(cx, |shell, cx| {
                let live = shell.active_tab().and_then(|tab| tab.design()).is_some_and(|view| view.entity_id() == me);
                shell.design_tab_body(&company, &design, live, me, &theme, cx)
            })
            .ok();
        div().debug_selector(|| "design-tab".into()).track_focus(&self.focus).size_full().flex().children(body)
    }
}
