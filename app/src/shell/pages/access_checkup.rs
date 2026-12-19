//! Settings › Access's checkup: every dependency a bot's work leans on, its state now, and the
//! one thing that fixes it. Folder trust, notifications, the agents (installed and signed in),
//! GitHub's `gh`, git, macOS folders, connectors, commands, Accessibility and Screen Recording.
//! Built from what was read ([`Inputs`]), so it is tested without the machine.

use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px};

use crate::notify::Permission;
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// How a dependency stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum State {
    Fine,
    /// Needs you: counted in the summary.
    NeedsYou,
    /// Not needed now, or can't be had here: shown, not counted.
    Off,
    /// Not read yet.
    Checking,
}

/// What a row's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Fix {
    /// Needs you, where the waiting requests are.
    NeedsYou,
    /// macOS's notification prompt, after the reason is read.
    TurnOnNotifications,
    /// A System Settings page.
    Open(&'static str),
    /// Settings › Agents.
    Agents,
    /// Terminal, where you sign in yourself (Loomfox never types there).
    Terminal,
    /// Settings › Connectors.
    Connectors,
}

/// One row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct Check {
    pub id: &'static str,
    pub title: String,
    pub line: String,
    pub state: State,
    pub fix: Option<(String, Fix)>,
}

/// An agent as read: installed, and signed in (None: not known).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct AgentRead {
    pub name: String,
    pub installed: bool,
    pub signed_in: Option<bool>,
}

/// GitHub's `gh` as read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum GhRead {
    #[default]
    Unknown,
    SignedIn(String),
    SignedOut,
    NotInstalled,
}

/// Everything the checkup reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct Inputs {
    pub folders_waiting: usize,
    pub commands_waiting: usize,
    pub git_waiting: usize,
    pub macos_waiting: usize,
    pub connectors_waiting: usize,
    pub notifications: Option<Permission>,
    /// macOS's prompt is up ("Waiting for macOS…").
    pub asking: bool,
    pub agents: Vec<AgentRead>,
    pub gh: GhRead,
    pub accessibility: Option<bool>,
    pub screen_recording: Option<bool>,
}

/// Privacy & Security › Accessibility.
pub(in crate::shell) const ACCESSIBILITY_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
/// Privacy & Security › Screen Recording.
pub(in crate::shell) const SCREEN_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
/// Notifications › Loomfox.
pub(in crate::shell) const NOTIFICATIONS_URL: &str = "x-apple.systempreferences:com.apple.Notifications-Settings.extension";

fn waiting(id: &'static str, title: String, count: usize, fine: String, waits: String) -> Check {
    if count == 0 {
        Check { id, title, line: fine, state: State::Fine, fix: None }
    } else {
        Check { id, title, line: waits, state: State::NeedsYou, fix: Some((t!("check.open_needs").into_owned(), Fix::NeedsYou)) }
    }
}

/// The rows, in the order they show.
pub(in crate::shell) fn checks(inputs: &Inputs) -> Vec<Check> {
    let mut rows = vec![waiting(
        "folders",
        t!("check.folders").into_owned(),
        inputs.folders_waiting,
        t!("check.folders_fine").into_owned(),
        if inputs.folders_waiting == 1 { t!("check.folders_wait_one").into_owned() } else { t!("check.folders_wait", count = inputs.folders_waiting).into_owned() },
    )];
    rows.push(notifications(inputs));
    rows.extend(agents(&inputs.agents));
    rows.push(match &inputs.gh {
        GhRead::Unknown => Check { id: "gh", title: t!("check.gh").into_owned(), line: t!("check.checking").into_owned(), state: State::Checking, fix: None },
        GhRead::SignedIn(login) => Check { id: "gh", title: t!("check.gh").into_owned(), line: t!("check.gh_in", login = login).into_owned(), state: State::Fine, fix: None },
        GhRead::SignedOut => Check {
            id: "gh",
            title: t!("check.gh").into_owned(),
            line: t!("check.gh_out").into_owned(),
            state: State::NeedsYou,
            fix: Some((t!("check.open_terminal").into_owned(), Fix::Terminal)),
        },
        GhRead::NotInstalled => Check { id: "gh", title: t!("check.gh").into_owned(), line: t!("check.gh_missing").into_owned(), state: State::Off, fix: None },
    });
    rows.push(waiting("git", t!("check.git").into_owned(), inputs.git_waiting, t!("check.git_fine").into_owned(), if inputs.git_waiting == 1 { t!("check.git_wait_one").into_owned() } else { t!("check.git_wait", count = inputs.git_waiting).into_owned() }));
    rows.push(waiting(
        "macos",
        t!("check.macos").into_owned(),
        inputs.macos_waiting,
        t!("check.macos_fine").into_owned(),
        if inputs.macos_waiting == 1 { t!("check.macos_wait_one").into_owned() } else { t!("check.macos_wait", count = inputs.macos_waiting).into_owned() },
    ));
    let mut connectors = waiting(
        "connectors",
        t!("check.connectors").into_owned(),
        inputs.connectors_waiting,
        t!("check.connectors_fine").into_owned(),
        if inputs.connectors_waiting == 1 { t!("check.connectors_wait_one").into_owned() } else { t!("check.connectors_wait", count = inputs.connectors_waiting).into_owned() },
    );
    if connectors.state == State::Fine {
        connectors.fix = Some((t!("check.open_connectors").into_owned(), Fix::Connectors));
    }
    rows.push(connectors);
    rows.push(waiting(
        "commands",
        t!("check.commands").into_owned(),
        inputs.commands_waiting,
        t!("check.commands_fine").into_owned(),
        if inputs.commands_waiting == 1 { t!("check.commands_wait_one").into_owned() } else { t!("check.commands_wait", count = inputs.commands_waiting).into_owned() },
    ));
    rows.push(privacy("accessibility", t!("check.accessibility").into_owned(), inputs.accessibility, ACCESSIBILITY_URL));
    rows.push(privacy("screen", t!("check.screen").into_owned(), inputs.screen_recording, SCREEN_URL));
    rows
}

fn notifications(inputs: &Inputs) -> Check {
    let title = t!("check.notifications").into_owned();
    let (line, state, fix) = match inputs.notifications {
        _ if inputs.asking => (t!("check.notify_waiting").into_owned(), State::Checking, None),
        None => (t!("check.checking").into_owned(), State::Checking, None),
        Some(Permission::Allowed) => (t!("check.notify_on").into_owned(), State::Fine, None),
        // The reason first; the button asks macOS.
        Some(Permission::NotAsked) => (t!("check.notify_why").into_owned(), State::NeedsYou, Some((t!("check.turn_on").into_owned(), Fix::TurnOnNotifications))),
        Some(Permission::Denied) => (t!("check.notify_off").into_owned(), State::NeedsYou, Some((t!("check.open_settings").into_owned(), Fix::Open(NOTIFICATIONS_URL)))),
        Some(Permission::Unavailable) => (t!("check.notify_unavailable").into_owned(), State::Off, None),
    };
    Check { id: "notifications", title, line, state, fix }
}

fn agents(agents: &[AgentRead]) -> Vec<Check> {
    let installed: Vec<&AgentRead> = agents.iter().filter(|agent| agent.installed).collect();
    if installed.is_empty() {
        return vec![Check {
            id: "agents",
            title: t!("check.agents").into_owned(),
            line: if agents.is_empty() { t!("check.checking").into_owned() } else { t!("check.agents_none").into_owned() },
            state: if agents.is_empty() { State::Checking } else { State::NeedsYou },
            fix: (!agents.is_empty()).then(|| (t!("check.open_agents").into_owned(), Fix::Agents)),
        }];
    }
    installed
        .into_iter()
        .map(|agent| {
            let (line, state, fix) = match agent.signed_in {
                Some(true) => (t!("check.agent_in").into_owned(), State::Fine, None),
                Some(false) => (t!("check.agent_out", name = agent.name).into_owned(), State::NeedsYou, Some((t!("check.open_terminal").into_owned(), Fix::Terminal))),
                None => (t!("check.agent_installed").into_owned(), State::Fine, None),
            };
            Check { id: "agent", title: agent.name.clone(), line, state, fix }
        })
        .collect()
}

fn privacy(id: &'static str, title: String, granted: Option<bool>, url: &'static str) -> Check {
    match granted {
        Some(true) => Check { id, title, line: t!("check.privacy_on").into_owned(), state: State::Fine, fix: None },
        // Only a bot that drives the screen needs it: shown, never counted against you.
        Some(false) => Check { id, title, line: t!("check.privacy_off").into_owned(), state: State::Off, fix: Some((t!("check.open_settings").into_owned(), Fix::Open(url))) },
        None => Check { id, title, line: t!("check.privacy_na").into_owned(), state: State::Off, fix: None },
    }
}

/// What the checkup reads off the UI thread ([`Shell::check_access`]).
#[derive(Clone, Debug, Default)]
pub(in crate::shell) struct CheckupRead {
    pub gh: GhRead,
    pub privacy: Option<crate::platform::Privacy>,
    pub checking: bool,
}

impl Shell {
    /// Reads what takes time (gh's sign-in, macOS's privacy settings) off the UI thread, and
    /// the agents again. Asks nothing: no prompt shows.
    pub(in crate::shell) fn check_access(&mut self, cx: &mut Context<Self>) {
        if self.co.checkup.checking {
            return;
        }
        self.co.checkup.checking = true;
        self.detect_agents(cx);
        self.refresh_plans(true, cx);
        let job = cx.background_executor().spawn(async move {
            let gh = if cfg!(feature = "screenshot") {
                match std::env::var("LOOMFOX_SCREENSHOT_GH").ok().as_deref() {
                    Some("") | None => GhRead::NotInstalled,
                    Some("out") => GhRead::SignedOut,
                    Some(login) => GhRead::SignedIn(login.to_string()),
                }
            } else if loomfox_core::pr::gh().is_none() {
                GhRead::NotInstalled
            } else {
                loomfox_core::github::signed_in().map_or(GhRead::SignedOut, GhRead::SignedIn)
            };
            (gh, crate::platform::privacy())
        });
        cx.spawn(async move |this, cx| {
            let (gh, privacy) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.co.checkup = CheckupRead { gh, privacy: Some(privacy), checking: false };
                cx.notify();
            });
        })
        .detach();
    }

    /// The checkup's inputs, from what the app holds now and the last read.
    fn checkup_inputs(&self) -> Inputs {
        use loomfox_core::approval::{AccessKind, Kind, Status};
        let mut inputs = Inputs::default();
        if let Some(company) = self.current_company() {
            for item in company.home.approvals.iter().filter(|item| item.status == Status::Pending) {
                match (item.kind, item.access.as_ref().map(|ask| ask.kind)) {
                    (Kind::Access, Some(AccessKind::FolderTrust)) => inputs.folders_waiting += 1,
                    (Kind::Access, Some(AccessKind::Command)) => inputs.commands_waiting += 1,
                    (Kind::Access, Some(AccessKind::Git)) => inputs.git_waiting += 1,
                    (Kind::Access, Some(AccessKind::Macos)) => inputs.macos_waiting += 1,
                    (Kind::Connector, _) => inputs.connectors_waiting += 1,
                    _ => {},
                }
            }
        }
        inputs.notifications = Some(crate::platform::banner_permission());
        inputs.asking = crate::platform::asking_banner_permission();
        if self.agents.detected {
            inputs.agents = self
                .agents
                .specs
                .iter()
                .filter(|spec| spec.enabled)
                .map(|spec| {
                    let installed = self.agents.found.get(&spec.command).is_some_and(Option::is_some);
                    let plan = crate::plan_usage::Agent::ALL.into_iter().find(|agent| agent.id() == spec.id);
                    let signed_in = plan.and_then(|agent| self.plans.usage.readings.get(&agent)).and_then(|(reading, _)| match reading {
                        crate::plan_usage::Reading::Ok { .. } | crate::plan_usage::Reading::NotReported => Some(true),
                        crate::plan_usage::Reading::NotSignedIn | crate::plan_usage::Reading::SignInAgain => Some(false),
                        _ => None,
                    });
                    AgentRead { name: spec.name.clone(), installed, signed_in }
                })
                .collect();
        }
        inputs.gh = self.co.checkup.gh.clone();
        if let Some(privacy) = self.co.checkup.privacy {
            inputs.accessibility = privacy.accessibility;
            inputs.screen_recording = privacy.screen_recording;
        }
        inputs
    }

    /// The checkup on Settings › Access: "2 need you · 7 fine", Check again, and a row per
    /// dependency with its fix.
    pub(in crate::shell) fn access_checkup(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rows = checks(&self.checkup_inputs());
        let (need, fine) = summary(&rows);
        let checking = self.co.checkup.checking;
        let head = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().flex_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("check.summary", need = need, fine = fine).into_owned()))
            .child(probed(
                "check-again",
                Button::new("check-again", t!("check.again"))
                    .size(ButtonSize::Sm)
                    .variant(ButtonVariant::Outline)
                    .disabled(checking)
                    .on_click(cx.listener(|this, _, _, cx| this.check_access(cx))),
            ));
        let list = rows.into_iter().enumerate().map(|(ix, row)| {
            let dot = match row.state {
                State::Fine => brand::success(),
                State::NeedsYou => brand::apricot(),
                State::Off | State::Checking => theme.muted_foreground,
            };
            let fix = row.fix.clone().map(|(label, fix)| {
                let id = SharedString::from(format!("check-fix-{}-{ix}", row.id));
                // Only a fix for something that needs you is the bright button.
                let variant = if row.state == State::NeedsYou { ButtonVariant::Default } else { ButtonVariant::Outline };
                probed(id.clone(), Button::new(id, label).size(ButtonSize::Sm).variant(variant).on_click(cx.listener(move |this, _, window, cx| this.apply_fix(&fix, window, cx))))
            });
            div()
                .id(SharedString::from(format!("check-{}-{ix}", row.id)))
                .flex()
                .items_center()
                .gap_3()
                .px_5()
                .py_3()
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_none().size(px(8.0)).rounded_full().bg(dot))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(row.title))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(row.line)),
                )
                .children(fix)
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(head)
            .child(div().flex().flex_col().rounded_lg().border_1().border_color(theme.border).bg(brand::panel_raised()).children(list))
            .into_any_element()
    }

    /// Turn on: macOS's notification prompt now, from your press (never at launch); the page
    /// shows "Waiting for macOS…" until it answers.
    pub(in crate::shell) fn turn_on_banners(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        crate::platform::ask_banner_permission();
        cx.spawn(async move |this, cx| {
            // At most 5 minutes, as long as macOS's prompt waits.
            for _ in 0..600 {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
                if !crate::platform::asking_banner_permission() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// A row's fix. Nothing here grants anything: it opens where you do it yourself.
    fn apply_fix(&mut self, fix: &Fix, window: &mut Window, cx: &mut Context<Self>) {
        match fix {
            Fix::NeedsYou => {
                self.close_settings(cx);
                self.go(crate::shell::templates::companies::Page::Inbox, cx);
            },
            Fix::TurnOnNotifications => self.turn_on_banners(window, cx),
            Fix::Open(url) => cx.open_url(url),
            Fix::Agents => self.open_settings_section(crate::shell::pages::settings_page::SettingsSection::Agents, window, cx),
            Fix::Connectors => self.open_settings_section(crate::shell::pages::settings_page::SettingsSection::Connectors, window, cx),
            Fix::Terminal => {
                if !cfg!(feature = "screenshot") {
                    let _ = loomfox_core::platform::command("open").args(["-a", "Terminal"]).spawn();
                }
            },
        }
        cx.notify();
    }
}

/// (need you, fine).
pub(in crate::shell) fn summary(rows: &[Check]) -> (usize, usize) {
    (rows.iter().filter(|row| row.state == State::NeedsYou).count(), rows.iter().filter(|row| row.state == State::Fine).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_fine() -> Inputs {
        Inputs {
            notifications: Some(Permission::Allowed),
            agents: vec![AgentRead { name: "Claude Code".into(), installed: true, signed_in: Some(true) }, AgentRead { name: "Codex".into(), installed: false, signed_in: None }],
            gh: GhRead::SignedIn("me".into()),
            accessibility: Some(true),
            screen_recording: Some(false),
            ..Inputs::default()
        }
    }

    #[test]
    fn every_dependency_has_a_row_and_only_real_problems_count() {
        let rows = checks(&all_fine());
        let ids: Vec<&str> = rows.iter().map(|row| row.id).collect();
        assert_eq!(ids, ["folders", "notifications", "agent", "gh", "git", "macos", "connectors", "commands", "accessibility", "screen"]);
        // Screen Recording off isn't counted: only a bot that drives the screen needs it.
        assert_eq!(summary(&rows), (0, 9));
        assert_eq!(rows.iter().find(|row| row.id == "screen").unwrap().fix, Some((t!("check.open_settings").into_owned(), Fix::Open(SCREEN_URL))));
    }

    #[test]
    fn each_problem_needs_you_with_its_own_fix() {
        let inputs = Inputs {
            folders_waiting: 2,
            commands_waiting: 1,
            git_waiting: 1,
            macos_waiting: 1,
            connectors_waiting: 1,
            notifications: Some(Permission::NotAsked),
            agents: vec![AgentRead { name: "Claude Code".into(), installed: true, signed_in: Some(false) }],
            gh: GhRead::SignedOut,
            ..all_fine()
        };
        let rows = checks(&inputs);
        assert_eq!(summary(&rows).0, 8);
        let fix = |id: &str| rows.iter().find(|row| row.id == id).unwrap().fix.clone().map(|(_, fix)| fix);
        assert_eq!(fix("folders"), Some(Fix::NeedsYou));
        assert_eq!(fix("notifications"), Some(Fix::TurnOnNotifications));
        assert_eq!(fix("agent"), Some(Fix::Terminal));
        assert_eq!(fix("gh"), Some(Fix::Terminal));
        assert_eq!(fix("commands"), Some(Fix::NeedsYou));
    }

    #[test]
    fn notifications_say_why_before_asking_and_wait_for_macos() {
        let mut inputs = Inputs { notifications: Some(Permission::NotAsked), ..Inputs::default() };
        let row = notifications(&inputs);
        assert_eq!(row.line, t!("check.notify_why"));
        inputs.asking = true;
        let row = notifications(&inputs);
        assert_eq!((row.state, row.line.as_str(), row.fix), (State::Checking, &*t!("check.notify_waiting"), None));
        inputs = Inputs { notifications: Some(Permission::Denied), ..Inputs::default() };
        assert_eq!(notifications(&inputs).fix.map(|(_, fix)| fix), Some(Fix::Open(NOTIFICATIONS_URL)));
        inputs.notifications = Some(Permission::Unavailable);
        assert_eq!(notifications(&inputs).state, State::Off);
    }

    #[test]
    fn no_agent_installed_needs_you_once() {
        let rows = agents(&[AgentRead { name: "Codex".into(), installed: false, signed_in: None }]);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].state, rows[0].fix.clone().map(|(_, fix)| fix)), (State::NeedsYou, Some(Fix::Agents)));
        assert_eq!(agents(&[])[0].state, State::Checking);
    }
}
