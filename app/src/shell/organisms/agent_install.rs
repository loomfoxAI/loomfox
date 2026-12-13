//! Installing an agent from Loomfox: Install on a "Not installed" row opens a sheet with the exact
//! command from the agent's docs, where it comes from and where it installs; only its Install
//! button runs it. The command runs in the user's login shell in a terminal shown in that sheet,
//! so the output is visible and prompts (a sudo password) are answered there. When it ends, the
//! agent is looked up on the PATH again: found is installed, anything else didn't finish.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Entity, Focusable, FontWeight, SharedString, Transformation, Window,
    div, percentage, prelude::*, px,
};
use loomfox_agents::catalog::{self, InstallMethod};

use crate::shell::Shell;
use crate::shell::organisms::menu::agent_mark;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, CIRCLE_ALERT, EXTERNAL_LINK, LOADER_CIRCLE, icon};
use crate::shell::organisms::terminal_view::TerminalView;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;

/// How long an installed agent may take to print its version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(in crate::shell) struct InstallUi {
    /// The agent whose confirm sheet is open.
    pub confirm: Option<String>,
    /// The agent whose install terminal the sheet shows.
    pub shown: Option<String>,
    pub runs: HashMap<String, Run>,
    /// Prerequisite program → found on the login shell's PATH; None until looked up.
    pub tools: Option<HashMap<&'static str, bool>>,
}

pub(in crate::shell) struct Run {
    pub view: Entity<TerminalView>,
    pub state: RunState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum RunState {
    Running,
    /// Ended; looking the agent up again.
    Checking,
    /// Found on the PATH, with the version it printed.
    Done(Option<String>),
    Failed,
}

/// An install control's pieces: see [`Shell::install_parts`].
pub(in crate::shell) struct InstallParts {
    pub main: Option<AnyElement>,
    pub docs: Option<AnyElement>,
    pub note: Option<AnyElement>,
}

/// What a "Not installed" row offers for an agent.
enum Offer {
    /// Its install method, ready to run.
    Install,
    /// Its method needs a program that isn't on the PATH.
    Needs(catalog::Needs),
    /// No confirmed method: only its docs.
    DocsOnly,
}

/// Where the install script runs and which PATH is searched afterwards: the stub folder of checks
/// and screenshots, else the login shell's (read again, as an installer may have changed it).
fn agent_path() -> String {
    std::env::var("LOOMFOX_AGENT_PATH")
        .ok()
        .filter(|path| !path.is_empty())
        .or_else(catalog::login_path)
        .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default())
}

/// The script an Install click runs. Tests never run one. Screenshot builds run only the fixture's
/// `LOOMFOX_FAKE_INSTALL`, never an agent's real installer.
fn script_for(method: &InstallMethod) -> Result<String, String> {
    if cfg!(test) {
        return Err("Installs don't run in tests.".into());
    }
    let run = if cfg!(feature = "screenshot") {
        std::env::var("LOOMFOX_FAKE_INSTALL")
            .ok()
            .filter(|script| !script.trim().is_empty())
            .ok_or("This build only runs a test installer.")?
    } else {
        method.command.to_string()
    };
    let shown = loomfox_agents::hook::sh_quote(&format!("$ {}", method.command));
    let mut script = format!("printf '%s\\n\\n' {shown}; {run}");
    if let Ok(path) = std::env::var("LOOMFOX_AGENT_PATH")
        && !path.is_empty()
    {
        script = format!("export PATH={}:\"$PATH\"; {script}", loomfox_agents::hook::sh_quote(&path));
    }
    Ok(script)
}

impl Shell {
    /// For the screenshot harness: `install_confirm=… install_shown=… installs=id:state,…`.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn install_summary(&self) -> String {
        let mut runs: Vec<String> = self
            .install
            .runs
            .iter()
            .map(|(id, run)| {
                let state = match &run.state {
                    RunState::Running => "running".to_string(),
                    RunState::Checking => "checking".to_string(),
                    RunState::Done(version) => format!("done@{}", version.as_deref().unwrap_or("-")),
                    RunState::Failed => "failed".to_string(),
                };
                format!("{id}:{state}")
            })
            .collect();
        runs.sort();
        format!(
            "install_confirm={} install_shown={} installs={}",
            self.install.confirm.as_deref().unwrap_or("-"),
            self.install.shown.as_deref().unwrap_or("-"),
            if runs.is_empty() { "-".to_string() } else { runs.join(",") }
        )
    }

    fn install_spec(&self, id: &str) -> Option<catalog::AgentSpec> {
        self.agents
            .specs
            .iter()
            .find(|spec| spec.id == id)
            .cloned()
            .or_else(|| catalog::builtins().into_iter().find(|spec| spec.id == id))
    }

    fn offer(&self, id: &str) -> Offer {
        let Some(method) = catalog::install_method(id) else { return Offer::DocsOnly };
        match method.needs {
            Some(needs)
                if self.install.tools.as_ref().is_some_and(|tools| tools.get(needs.program()) == Some(&false)) =>
            {
                Offer::Needs(needs)
            },
            _ => Offer::Install,
        }
    }

    /// Looks up the programs install methods need (npm, brew, python3), off the UI thread.
    pub(in crate::shell) fn check_install_tools(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move {
            let path = agent_path();
            catalog::Needs::ALL
                .iter()
                .map(|needs| (needs.program(), catalog::find_on_path(needs.program(), &path).is_some()))
                .collect::<HashMap<_, _>>()
        });
        cx.spawn(async move |this, cx| {
            let tools = task.await;
            let _ = this.update(cx, |this, cx| {
                this.install.tools = Some(tools);
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::shell) fn open_install(&mut self, id: &str, cx: &mut Context<Self>) {
        if catalog::install_method(id).is_none() {
            if let Some(url) = catalog::docs_url(id) {
                self.open_docs(url, cx);
            }
            return;
        }
        if self.install.runs.get(id).is_some_and(|run| run.state != RunState::Failed) {
            self.install.shown = Some(id.to_string());
        } else {
            self.install.confirm = Some(id.to_string());
            self.install.shown = None;
        }
        if self.install.tools.is_none() {
            self.check_install_tools(cx);
        }
        cx.notify();
    }

    pub(in crate::shell) fn start_install(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.install.confirm = None;
        let (Some(spec), Some(method)) = (self.install_spec(&id), catalog::install_method(&id)) else { return };
        let script = match script_for(&method) {
            Ok(script) => script,
            Err(error) => {
                self.onboarding.message = Some((false, error));
                cx.notify();
                return;
            },
        };
        let home = loomfox_core::platform::home().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
        let mut env = HashMap::new();
        if cfg!(feature = "screenshot") {
            env.insert("LOOMFOX_INSTALL_COMMAND".to_string(), spec.command.clone());
        }
        let name = format!("Install {}", spec.name);
        let mono = self.mono.clone();
        let view = cx.new(|cx| TerminalView::command(name, script, home, env, mono, cx));
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        let ended = id.clone();
        cx.subscribe(&view, move |this, _, _: &crate::shell::organisms::terminal_view::Exited, cx| this.install_ended(&ended, cx))
            .detach();
        window.focus(&view.focus_handle(cx), cx);
        self.install.runs.insert(id.clone(), Run { view, state: RunState::Running });
        self.install.shown = Some(id);
        cx.notify();
    }

    /// The installer ended: is the agent on the PATH now?
    fn install_ended(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(spec) = self.install_spec(id) else { return };
        if let Some(run) = self.install.runs.get_mut(id) {
            run.state = RunState::Checking;
        }
        let task = cx.background_executor().spawn(async move {
            let path = agent_path();
            catalog::find_on_path(&spec.command, &path).map(|program| catalog::version(&program, VERSION_TIMEOUT))
        });
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(run) = this.install.runs.get_mut(&id) {
                    run.state = match found {
                        Some(version) => RunState::Done(version),
                        None => RunState::Failed,
                    };
                }
                // Everything that lists agents looks again.
                this.agents.path = None;
                this.detect_agents(cx);
                this.check_setup(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// What a "Not installed" row shows on its right: Install (or what its method needs, or
    /// Installing…, or that it didn't finish) and How to install. Probes are `{place}-…-{id}`.
    pub(in crate::shell) fn install_control(&self, place: &str, id: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let parts = self.install_parts(place, id, theme, cx);
        div()
            .flex()
            .items_center()
            .gap_1()
            .children(parts.note)
            .children(parts.main)
            .children(parts.docs)
            .into_any_element()
    }

    /// The pieces of [`Self::install_control`], for layouts that place them apart (the setup
    /// flow's agent cards): the action, "How to install" (until installed) and why the last
    /// install didn't finish.
    pub(in crate::shell) fn install_parts(&self, place: &str, id: &str, theme: &Theme, cx: &mut Context<Self>) -> InstallParts {
        let docs = catalog::docs_url(id);
        let docs_link = docs.map(|url| {
            probed(
                format!("{place}-docs-{id}"),
                Button::new(SharedString::from(format!("{place}-docs-{id}")), "How to install")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .trailing(icon(EXTERNAL_LINK).size(px(11.0)).text_color(theme.muted_foreground))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_docs(url, cx))),
            )
        });
        let open = |label: &'static str, variant: ButtonVariant, cx: &mut Context<Self>| {
            let target = id.to_string();
            probed(
                format!("{place}-install-{id}"),
                Button::new(SharedString::from(format!("{place}-install-{id}")), label)
                    .variant(variant)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(move |this, _, _, cx| this.open_install(&target, cx))),
            )
        };
        let state = self.install.runs.get(id).map(|run| run.state.clone());
        let mut note = None;
        let main: Option<AnyElement> = match state {
            Some(RunState::Running | RunState::Checking) => {
                let target = id.to_string();
                Some(
                    div()
                        .id(SharedString::from(format!("{place}-installing-{id}")))
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .on_click(cx.listener(move |this, _, _, cx| this.open_install(&target, cx)))
                        .child(spinner(theme))
                        .child("Installing…")
                        .into_any_element(),
                )
            },
            Some(RunState::Done(version)) => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(icon(CHECK).size(px(13.0)).text_color(brand::success()))
                    .child(version.unwrap_or_else(|| "Installed".into()))
                    .into_any_element(),
            ),
            Some(RunState::Failed) => {
                let target = id.to_string();
                note = Some(
                    div()
                        .id(SharedString::from(format!("{place}-failed-{id}")))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(theme.destructive)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.install.shown = Some(target.clone());
                            cx.notify();
                        }))
                        .child("Install didn't finish — see the terminal")
                        .into_any_element(),
                );
                Some(open("Install", ButtonVariant::Outline, cx))
            },
            None => match self.offer(id) {
                Offer::Install => Some(open("Install", ButtonVariant::Outline, cx)),
                Offer::Needs(needs) => {
                    let url = needs.url();
                    Some(probed(
                        format!("{place}-needs-{id}"),
                        Button::new(SharedString::from(format!("{place}-needs-{id}")), needs.label())
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Xs)
                            .trailing(icon(EXTERNAL_LINK).size(px(11.0)).text_color(theme.muted_foreground))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_docs(url, cx))),
                    ))
                },
                Offer::DocsOnly => None,
            },
        };
        let finished = matches!(self.install.runs.get(id).map(|run| &run.state), Some(RunState::Done(_)));
        InstallParts { main, docs: docs_link.filter(|_| !finished), note }
    }

    /// The confirm sheet, then the install's terminal. Drawn over everything, Settings and the
    /// setup flow included.
    pub(in crate::shell) fn install_sheet(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = self.install.confirm.clone().or_else(|| self.install.shown.clone());
        let open = id.is_some();
        let spec = id.as_deref().and_then(|id| self.install_spec(id));
        let method = id.as_deref().and_then(catalog::install_method);
        let close = cx.listener(|this, open: &bool, _, cx| {
            if !*open {
                this.install.confirm = None;
                this.install.shown = None;
                this.onboarding.needs_focus = true;
                cx.notify();
            }
        });
        let dialog = Dialog::new("agent-install", open).width(px(620.0)).on_open_change(close);
        let (Some(id), Some(spec), Some(method)) = (id, spec, method) else {
            return dialog.into_any_element();
        };
        let field = |label: &'static str, value: AnyElement| {
            div()
                .w_full()
                .flex()
                .gap_3()
                .child(div().w(px(88.0)).flex_none().text_xs().text_color(theme.muted_foreground).child(label))
                .child(div().flex_1().min_w_0().child(value))
        };
        if self.install.confirm.is_some() {
            let needs = match self.offer(&id) {
                Offer::Needs(needs) => Some(needs),
                _ => None,
            };
            let checking = method.needs.is_some() && self.install.tools.is_none();
            let source = method.source;
            let body = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_3()
                .child(field(
                    "Command",
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(brand::panel_raised())
                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                        .text_xs()
                        .child(method.command)
                        .into_any_element(),
                ))
                .child(field(
                    "Source",
                    probed(
                        "install-source",
                        Button::new("install-source", source)
                            .variant(ButtonVariant::Link)
                            .size(ButtonSize::Xs)
                            .trailing(icon(EXTERNAL_LINK).size(px(11.0)).text_color(theme.muted_foreground))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_docs(source, cx))),
                    ),
                ))
                .child(field("Installs to", div().text_xs().child(method.installs_to).into_any_element()))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("It runs in your login shell in a terminal here, so you see what it prints and can answer anything it asks. Nothing runs until you click Install."),
                )
                .when_some(needs, |this, needs| {
                    let url = needs.url();
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(brand::apricot())
                            .child(icon(CIRCLE_ALERT).size(px(13.0)).text_color(brand::apricot()))
                            .child(format!("{}: this command uses {}.", needs.label(), needs.program()))
                            .child(
                                Button::new("install-needs", format!("Get {}", needs.name()))
                                    .variant(ButtonVariant::Link)
                                    .size(ButtonSize::Xs)
                                    .on_click(cx.listener(move |this, _, _, cx| this.open_docs(url, cx))),
                            ),
                    )
                });
            let target = id.clone();
            let footer =
                div()
                    .flex()
                    .gap_2()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("install-sheet-", &bounds))
                    .child(Button::new("install-cancel", "Cancel").variant(ButtonVariant::Outline).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.install.confirm = None;
                            this.onboarding.needs_focus = true;
                            cx.notify();
                        }),
                    ))
                    .child(Button::new("install-run", "Install").disabled(needs.is_some() || checking).on_click(
                        cx.listener(move |this, _, window, cx| this.start_install(target.clone(), window, cx)),
                    ));
            return dialog
                .title(format!("Install {}?", spec.name))
                .description("From the agent's own install instructions.")
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(agent_mark(&spec.id, &spec.name, 24.0))
                                .child(div().font_weight(FontWeight::MEDIUM).child(spec.name.clone())),
                        )
                        .child(body),
                )
                .footer(footer)
                .into_any_element();
        }
        let Some(run) = self.install.runs.get(&id) else { return dialog.into_any_element() };
        let (title, status): (String, AnyElement) = match &run.state {
            RunState::Running => (
                format!("Installing {}", spec.name),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(spinner(theme))
                    .child("Installing… Answer here if it asks for anything.")
                    .into_any_element(),
            ),
            RunState::Checking => (
                format!("Installing {}", spec.name),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(spinner(theme))
                    .child(format!("Looking for {} on your PATH…", spec.command))
                    .into_any_element(),
            ),
            RunState::Done(version) => (
                format!("{} is installed", spec.name),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(icon(CHECK).size(px(14.0)).text_color(brand::success()))
                    .child(match version {
                        Some(version) => format!("{} {version} is on your PATH.", spec.name),
                        None => format!("{} is on your PATH.", spec.name),
                    })
                    .into_any_element(),
            ),
            RunState::Failed => (
                "Install didn't finish".to_string(),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.destructive)
                    .child(icon(CIRCLE_ALERT).size(px(14.0)).text_color(theme.destructive))
                    .child(format!(
                        "{} isn't on your PATH yet. See the terminal above for what happened.",
                        spec.command
                    ))
                    .into_any_element(),
            ),
        };
        let running = matches!(run.state, RunState::Running | RunState::Checking);
        let failed = run.state == RunState::Failed;
        let retry = id.clone();
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("install-sheet-", &bounds))
            .child(
                Button::new("install-close", if running { "Hide" } else { "Close" })
                    .variant(if failed || running { ButtonVariant::Outline } else { ButtonVariant::Default })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.install.shown = None;
                        this.onboarding.needs_focus = true;
                        cx.notify();
                    })),
            )
            .when(failed, |this| {
                this.child(
                    Button::new("install-retry", "Install again")
                        .on_click(cx.listener(move |this, _, _, cx| this.open_install(&retry, cx))),
                )
            });
        dialog
            .title(title)
            .description(method.command)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .h(px(300.0))
                            .flex()
                            .rounded(px(8.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(theme.border)
                            .child(run.view.clone()),
                    )
                    .child(status),
            )
            .footer(footer)
            .into_any_element()
    }
}

fn spinner(theme: &Theme) -> AnyElement {
    icon(LOADER_CIRCLE)
        .size(px(13.0))
        .text_color(theme.muted_foreground)
        .with_animation("install-spin", Animation::new(Duration::from_millis(900)).repeat(), |icon, delta| {
            icon.with_transformation(Transformation::rotate(percentage(delta)))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_never_run_an_installer() {
        for spec in catalog::builtins() {
            if let Some(method) = catalog::install_method(&spec.id) {
                assert!(script_for(&method).is_err(), "{}", spec.id);
            }
        }
    }
}
