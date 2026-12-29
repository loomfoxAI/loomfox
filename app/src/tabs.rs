//! What a tab can hold. Only terminals run processes and write session records; the other
//! kinds are views of a file, a page or a simulator.

use gpui::{AnyView, App, Entity, FocusHandle, Focusable};
use loomfox_agents::SessionStatus;

use crate::shell::organisms::browser::BrowserView;
use crate::shell::organisms::design_canvas::DesignCanvasView;
use crate::shell::organisms::diff_view::DiffView;
use crate::shell::organisms::markdown::MarkdownView;
use crate::shell::organisms::simulator::SimulatorView;
use crate::shell::organisms::terminal_view::{Launch, TerminalView};
use crate::shell::organisms::viewer::FileViewer;

#[derive(Clone)]
pub enum Tab {
    Terminal(Entity<TerminalView>),
    Markdown(Entity<MarkdownView>),
    Viewer(Entity<FileViewer>),
    Simulator(Entity<SimulatorView>),
    Browser(Entity<BrowserView>),
    Diff(Entity<DiffView>),
    /// A design's versions on a canvas (dev-only prototype).
    Design(Entity<DesignCanvasView>),
}

/// A tab and the fox it was opened as.
#[derive(Clone)]
pub struct OpenTab {
    pub tab: Tab,
    pub fox: Option<String>,
    /// A title the user gave it, instead of the program's.
    pub name: Option<String>,
}

/// The small mark before a tab's title.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Shell,
    Agent { id: String, name: String },
    Markdown,
    File,
    Mobile,
    Browser,
}

impl OpenTab {
    pub fn title(&self, cx: &App) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match &self.tab {
            Tab::Terminal(view) => view.read(cx).title(),
            Tab::Markdown(view) => view.read(cx).title(cx),
            Tab::Viewer(view) => view.read(cx).title(),
            Tab::Simulator(view) => view.read(cx).title(),
            Tab::Browser(view) => view.read(cx).title(),
            Tab::Diff(view) => view.read(cx).title(),
            Tab::Design(view) => view.read(cx).title(),
        }
    }

    /// A terminal's session status; other tabs have none.
    pub fn status(&self, cx: &App) -> Option<SessionStatus> {
        self.terminal().map(|view| view.read(cx).status())
    }

    pub fn terminal(&self) -> Option<&Entity<TerminalView>> {
        match &self.tab {
            Tab::Terminal(view) => Some(view),
            _ => None,
        }
    }

    pub fn simulator(&self) -> Option<&Entity<SimulatorView>> {
        match &self.tab {
            Tab::Simulator(view) => Some(view),
            _ => None,
        }
    }

    pub fn design(&self) -> Option<&Entity<DesignCanvasView>> {
        match &self.tab {
            Tab::Design(view) => Some(view),
            _ => None,
        }
    }

    pub fn browser(&self) -> Option<&Entity<BrowserView>> {
        match &self.tab {
            Tab::Browser(view) => Some(view),
            _ => None,
        }
    }

    pub fn mark(&self, cx: &App) -> Mark {
        match &self.tab {
            Tab::Terminal(view) => match view.read(cx).launch() {
                // A shell the user started an agent in shows that agent while it runs.
                Launch::Shell => match view.read(cx).front_agent() {
                    Some(agent) => Mark::Agent { id: agent.id.clone(), name: agent.name.clone() },
                    None => Mark::Shell,
                },
                Launch::Agent(agent) => Mark::Agent { id: agent.id.clone(), name: agent.name.clone() },
            },
            Tab::Markdown(_) => Mark::Markdown,
            Tab::Viewer(_) | Tab::Diff(_) | Tab::Design(_) => Mark::File,
            Tab::Simulator(_) => Mark::Mobile,
            Tab::Browser(_) => Mark::Browser,
        }
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.tab {
            Tab::Terminal(view) => view.read(cx).focus_handle(cx),
            Tab::Markdown(view) => view.read(cx).focus_handle(cx),
            Tab::Viewer(view) => view.read(cx).focus_handle(cx),
            Tab::Simulator(view) => view.read(cx).focus_handle(cx),
            Tab::Browser(view) => view.read(cx).focus_handle(cx),
            Tab::Diff(view) => view.read(cx).focus_handle(cx),
            Tab::Design(view) => view.read(cx).focus_handle(cx),
        }
    }

    pub fn view(&self) -> AnyView {
        match &self.tab {
            Tab::Terminal(view) => view.clone().into(),
            Tab::Markdown(view) => view.clone().into(),
            Tab::Viewer(view) => view.clone().into(),
            Tab::Simulator(view) => view.clone().into(),
            Tab::Browser(view) => view.clone().into(),
            Tab::Diff(view) => view.clone().into(),
            Tab::Design(view) => view.clone().into(),
        }
    }
}
