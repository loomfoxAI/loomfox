//! Settings › Storage: what Loomfox keeps on disk and the cleanup rules, plus the one-time Home
//! notice offering to clear worktrees of merged tasks. Every rule ships off; nothing is cleared
//! until the user turns a rule on or presses Run now.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px};
use loomfox_core::Loomfox;
use loomfox_core::cleanup::{self, Candidate, Folder, InactiveThen, LastRun, Places, ProjectMode, ProjectRules, Rule, Rules, Usage, human_bytes};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::settings_page::SettingsSection;
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::Side;
use crate::ui::switch::Switch;

/// How often the rules that are on run while the app is open.
const EVERY: Duration = Duration::from_secs(3600);
/// The first look after launch, for Home's notice.
const FIRST_LOOK: Duration = Duration::from_secs(3);
/// Under this much free space the page says the disk is almost full.
const LOW_DISK: u64 = 10_000_000_000;
const DAYS: [u32; 5] = [7, 14, 30, 60, 90];
/// How many folders "Show biggest folders" lists.
const BIGGEST: usize = 10;

#[derive(Default)]
pub(in crate::shell) struct StorageUi {
    pub found: Vec<Candidate>,
    pub usage: Option<Usage>,
    pub measured: Option<Instant>,
    pub scanning: bool,
    pub running: bool,
    /// The rule whose matches are listed.
    pub show: Option<Rule>,
    /// Every worktree listed (Review worktrees…).
    pub review: bool,
    pub error: Option<String>,
    /// A rule is on somewhere: Loomfox-wide, or in a project's own rules.
    pub any_on: bool,
    /// Finished workflow runs, for "Clear finished workflow runs".
    pub workflows: Vec<cleanup::WorkflowRun>,
    pub show_workflows: bool,
    /// When the hourly check runs next.
    pub next_run: Option<Instant>,
    /// What the last cleanup since launch did, even when it cleared nothing (the log only has
    /// lines for what it looked at).
    pub last_run: Option<LastRun>,
    /// Show biggest folders: listed, measured (None until then), being measured.
    pub show_biggest: bool,
    pub biggest: Option<Vec<Folder>>,
    pub sizing_biggest: bool,
    /// The inactive rule's "Then:" menu is open.
    pub then_open: bool,
}

/// The folders live sessions work in; None when the session host can't be asked.
fn live_folders() -> Option<Vec<PathBuf>> {
    let host = crate::host::shared()?;
    let sessions = host.list().ok()?;
    Some(
        sessions
            .iter()
            .filter(|info| info.exited.is_none())
            .filter_map(|info| info.meta["worktree"].as_str().map(PathBuf::from))
            .collect(),
    )
}

/// The session files of running sessions, for the mailbox; empty when the host can't be asked.
pub(crate) fn live_session_files() -> Vec<PathBuf> {
    let Some(host) = crate::host::shared() else { return Vec::new() };
    host.list()
        .unwrap_or_default()
        .iter()
        .filter(|info| info.exited.is_none())
        .filter_map(|info| info.meta["session"].as_str().map(PathBuf::from))
        .collect()
}

impl Shell {
    pub(in crate::shell) fn cleanup_rules(&self) -> Rules {
        self.root.as_deref().map(cleanup::rules).unwrap_or_default()
    }

    /// The first scan soon after launch, then the rules that are on every hour.
    pub(in crate::shell) fn start_storage(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_LOOK).await;
            if this.update(cx, |this, cx| this.refresh_storage(cx)).is_err() {
                return;
            }
            loop {
                if this.update(cx, |this, _| this.storage.next_run = Some(Instant::now() + EVERY)).is_err() {
                    return;
                }
                cx.background_executor().timer(EVERY).await;
                let on = this.update(cx, |this, _| this.storage.any_on || this.cleanup_rules().anything_on());
                match on {
                    Ok(true) => {
                        if this.update(cx, |this, cx| this.run_cleanup(cx)).is_err() {
                            return;
                        }
                    },
                    Ok(false) => {},
                    Err(_) => return,
                }
            }
        })
        .detach();
    }

    /// Scans and measures off the UI thread.
    pub(in crate::shell) fn refresh_storage(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        if self.storage.scanning {
            return;
        }
        self.storage.scanning = true;
        let task = cx.background_executor().spawn(async move {
            let loomfox = Loomfox::open(&root).map_err(|error| error.to_string())?;
            let rules = cleanup::rules(&root);
            let live = live_folders();
            let found = cleanup::scan(&loomfox, &rules, live.as_deref());
            let home = loomfox_core::platform::home().filter(|home| !home.is_empty()).map(PathBuf::from);
            let any_on = cleanup::any_on_anywhere(&loomfox, &rules);
            let workflows = cleanup::workflow_runs(&loomfox, live.as_deref());
            Ok::<_, String>((found, cleanup::measure(&loomfox, home.as_deref()), any_on, workflows))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.storage.scanning = false;
                match result {
                    Ok((found, usage, any_on, workflows)) => {
                        this.storage.found = found;
                        this.storage.workflows = workflows;
                        this.storage.any_on = any_on;
                        this.storage.usage = Some(usage);
                        this.storage.measured = Some(Instant::now());
                        this.storage.error = None;
                    },
                    Err(error) => this.storage.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Clears what the rules that are on match, each checked again first, then scans again.
    pub(in crate::shell) fn run_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        if self.storage.running {
            return;
        }
        self.storage.running = true;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let loomfox = Loomfox::open(&root).map_err(|error| error.to_string())?;
            let rules = cleanup::rules(&root);
            let live = live_folders();
            let outcomes = cleanup::run(&loomfox, &rules, live.as_deref(), &Places::from_env(), false);
            cleanup::trim_records(&loomfox, &rules);
            Ok::<_, String>(outcomes)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.storage.running = false;
                match result {
                    Ok(outcomes) => {
                        let cleared = outcomes.iter().filter(|outcome| outcome.outcome == "cleared");
                        this.storage.last_run = Some(cleared.fold(
                            LastRun { at: loomfox_core::time::now_secs(), ..LastRun::default() },
                            |run, outcome| LastRun { cleared: run.cleared + 1, bytes: run.bytes + outcome.bytes, ..run },
                        ));
                        // What was cleared no longer counts among the biggest folders.
                        this.storage.biggest = None;
                    },
                    Err(error) => this.storage.error = Some(error),
                }
                this.reload(cx);
                this.refresh_storage(cx);
            });
        })
        .detach();
    }

    /// Measures the biggest folders off the UI thread, for "Show biggest folders".
    fn measure_biggest(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        if self.storage.sizing_biggest {
            return;
        }
        self.storage.sizing_biggest = true;
        let task = cx.background_executor().spawn(async move {
            let loomfox = Loomfox::open(&root).map_err(|error| error.to_string())?;
            Ok::<_, String>(cleanup::biggest_folders(&loomfox, BIGGEST))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.storage.sizing_biggest = false;
                match result {
                    Ok(folders) => this.storage.biggest = Some(folders),
                    Err(error) => this.storage.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn change_rules(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Rules)) {
        let Some(root) = self.root.clone() else { return };
        let mut rules = cleanup::rules(&root);
        let days = rules.inactive_days;
        change(&mut rules);
        if let Err(error) = cleanup::save_rules(&root, &rules) {
            self.storage.error = Some(format!("Couldn't save the cleanup rules: {error}"));
        }
        if rules.inactive_days != days {
            self.refresh_storage(cx);
        }
        cx.notify();
    }

    /// The worktrees `rule` would clear now, and their size.
    fn clears(&self, rule: Rule) -> (usize, u64) {
        let found = self.storage.found.iter().filter(|found| found.clears_by(rule));
        found.fold((0, 0), |(n, bytes), found| (n + 1, bytes + found.bytes))
    }

    /// The offer to turn on the merged rule: on Home once (until dismissed), and at the top of
    /// Storage. Only when that rule is off and would clear something; it shows what first.
    pub(in crate::shell) fn cleanup_offer(&self, home: bool, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rules = self.cleanup_rules();
        let (n, bytes) = self.clears(Rule::Merged);
        if rules.merged || n == 0 || rules.offer_dismissed {
            return None;
        }
        let worktrees = if n == 1 { "1 worktree".to_string() } else { format!("{n} worktrees") };
        let prefix = if home { "home-cleanup" } else { "storage-offer" };
        let show = probed(
            format!("{prefix}-show"),
            div()
                .id(SharedString::from(format!("{prefix}-show")))
                .text_color(brand::apricot())
                .cursor_pointer()
                .child("Show")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.storage.show = Some(Rule::Merged);
                    this.open_settings_section(SettingsSection::Storage, window, cx);
                })),
        );
        let turn_on = probed(
            format!("{prefix}-on"),
            Button::new(SharedString::from(format!("{prefix}-on")), "Turn on and clear").size(ButtonSize::Sm).on_click(cx.listener(
                |this, _, _, cx| {
                    this.change_rules(cx, |rules| rules.merged = true);
                    this.run_cleanup(cx);
                },
            )),
        );
        // One dismissal for both places: Not now on Home or on Storage hides the offer in both.
        let not_now = probed(
            format!("{prefix}-dismiss"),
            Button::new(SharedString::from(format!("{prefix}-dismiss")), "Not now")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Sm)
                .on_click(cx.listener(|this, _, _, cx| this.change_rules(cx, |rules| rules.offer_dismissed = true))),
        );
        Some(
            div()
                .id(SharedString::from(prefix))
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py(px(10.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Clear worktrees of merged tasks?"))
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("{worktrees} · {} ·", human_bytes(bytes)))
                                .child(show),
                        ),
                )
                .child(not_now)
                .child(turn_on)
                .into_any_element(),
        )
    }

    pub(in crate::shell) fn storage_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rules = self.cleanup_rules();
        let section = |title: &str, line: String, body: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
                .child(div().text_sm().text_color(theme.muted_foreground).child(line))
                .child(body)
        };
        let card = |rows: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .px_5()
                .py_4()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .children(rows)
                .into_any_element()
        };
        let mut page = div().flex().flex_col().gap_6();
        if let Some(error) = &self.storage.error {
            page = page.child(div().text_sm().text_color(theme.destructive).child(error.clone()));
        }
        page = page.children(self.cleanup_offer(false, theme, cx));

        // On disk.
        let usage = self.storage.usage.clone().unwrap_or_default();
        let history = usage.claude_history + usage.codex_history;
        let free = usage.free.map(|free| format!(" Your disk has {} free.", human_bytes(free))).unwrap_or_default();
        let measured = match (self.storage.scanning, self.storage.measured) {
            (true, _) | (false, None) => "Measuring…".to_string(),
            (false, Some(at)) => {
                let secs = at.elapsed().as_secs();
                if secs < 60 { "Measured just now".into() } else { format!("Measured {}m ago", secs / 60) }
            },
        };
        let parts = [
            (usage.task_worktrees, brand::fox_orange(), "Task worktrees"),
            (history, gpui::rgb(0x8AB4FF).into(), "Agent history"),
            (usage.run_logs, gpui::rgb(0xC9A2F2).into(), "Run logs"),
            (usage.archived_bots, gpui::rgb(0xE8C468).into(), "Archived bots"),
            (usage.own_worktrees, gpui::rgb(0x7AD9A0).into(), "Your own worktrees"),
            (usage.other, gpui::rgb(0x3A3A3D).into(), "Everything else"),
        ];
        let total: u64 = parts.iter().map(|part| part.0).sum::<u64>().max(1);
        let bar = div().flex().h(px(10.0)).rounded(px(6.0)).overflow_hidden().gap(px(2.0)).children(
            parts.iter().filter(|part| part.0 > 0).map(|(bytes, color, _)| {
                div().h_full().flex_basis(gpui::relative(0.0)).flex_grow(*bytes as f32 / total as f32).bg(*color)
            }),
        );
        let legend = div().flex().flex_wrap().gap_4().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).children(
            parts.iter().map(|(bytes, color, label)| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(8.0)).rounded(px(2.0)).bg(*color))
                    .child(format!("{label} {}", human_bytes(*bytes)))
            }),
        );
        let low = usage.free.is_some_and(|free| free < LOW_DISK).then(|| {
            probed(
                "storage-low-disk",
                div().text_sm().text_color(brand::apricot()).child("Your disk is almost full. Review worktrees to see what can go."),
            )
        });
        let review = probed(
            "storage-review",
            Button::new("storage-review", if self.storage.review { "Hide worktrees" } else { "Review worktrees…" })
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Sm)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.storage.review = !this.storage.review;
                    cx.notify();
                })),
        );
        let biggest = probed(
            "storage-biggest",
            Button::new("storage-biggest", if self.storage.show_biggest { "Hide biggest folders" } else { "Show biggest folders" })
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Sm)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.storage.show_biggest = !this.storage.show_biggest;
                    if this.storage.show_biggest && this.storage.biggest.is_none() {
                        this.measure_biggest(cx);
                    }
                    cx.notify();
                })),
        );
        let again = probed(
            "storage-measure",
            Button::new("storage-measure", "Measure again")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Sm)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_storage(cx);
                    this.storage.biggest = None;
                    if this.storage.show_biggest {
                        this.measure_biggest(cx);
                    }
                })),
        );
        let mut disk_rows = vec![bar.into_any_element(), legend.into_any_element()];
        disk_rows.extend(low.map(IntoElement::into_any_element));
        disk_rows.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(review)
                .child(biggest)
                .child(again)
                .child(div().ml_auto().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(measured))
                .into_any_element(),
        );
        if self.storage.review {
            disk_rows.push(self.match_list(None, theme));
        }
        if self.storage.show_biggest {
            disk_rows.push(self.biggest_list(theme, cx));
        }
        page = page.child(section(
            "On disk",
            format!("Loomfox uses {}.{free}", human_bytes(usage.loomfox_total())),
            card(disk_rows),
        ));

        // Automatic cleanup.
        let log = self.root.as_deref().map(cleanup::history).unwrap_or_default();
        // This session's last run knows when nothing was cleared; the log covers earlier ones.
        let last = match (self.storage.last_run, cleanup::last_run(&log)) {
            (Some(here), Some(logged)) => Some(if logged.at > here.at { logged } else { here }),
            (here, logged) => here.or(logged),
        };
        let now = loomfox_core::time::now_secs();
        let any_on = rules.anything_on() || self.storage.any_on;
        let when = if any_on {
            let mut when = "Checks every hour while Loomfox is open.".to_string();
            if let Some(last) = last {
                when.push_str(&format!(" Last run {} {}.", loomfox_core::time::ago(last.at, now), last_run_did(&last)));
            }
            if let Some(next) = self.storage.next_run {
                let minutes = next.saturating_duration_since(Instant::now()).as_secs().div_ceil(60).max(1);
                when.push_str(&format!(" Next run in {minutes}m."));
            }
            when
        } else {
            "Every rule is off, so nothing is cleared. Turn one on to have it checked every hour.".into()
        };
        let mut rule_rows: Vec<AnyElement> = Vec::new();
        let own_line = format!("Worktrees you made from + with no commits or edits after {}.", days(cleanup::OWN_MIN_AGE_SECS / 86_400));
        for (rule, title, line) in [
            (Rule::Merged, "Clear worktrees of merged tasks", "The task is Done and its branch is in its base branch."),
            (Rule::Cancelled, "Clear worktrees of cancelled tasks", "The task was discarded and has no uncommitted changes."),
            (Rule::Inactive, "Clear inactive worktrees", "No commits, edits or task changes for"),
            (Rule::OwnUnchanged, "Clear your own unchanged worktrees", own_line.as_str()),
        ] {
            rule_rows.push(self.rule_row(rule, title, line, &rules, theme, cx));
        }
        rule_rows.push(self.workflow_row(&rules, theme, cx));
        let can_run = any_on && !self.storage.running;
        rule_rows.push(
            div()
                .flex()
                .items_center()
                .gap_3()
                .pt_2()
                .border_t_1()
                .border_color(theme.border)
                .child(probed(
                    "storage-run",
                    Button::new("storage-run", if self.storage.running { "Clearing…" } else { "Run now" })
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .disabled(!can_run)
                        .on_click(cx.listener(|this, _, _, cx| this.run_cleanup(cx))),
                ))
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Only the folder is cleared. The task and its branch stay, and starting the task again brings the folder back."),
                )
                .into_any_element(),
        );
        page = page.child(section("Automatic cleanup", when, card(rule_rows)));

        // Always kept.
        let kept = [
            "A bot or terminal is running in it",
            "The task is in progress, in review or blocked, or waits on an approval",
            "Uncommitted changes, unpushed commits, or a branch not in its base branch yet",
            "An unresolved memory merge from a run in it",
            "Pinned (locked) worktrees, and every project’s main checkout",
        ];
        let mut kept_rows: Vec<AnyElement> = kept
            .iter()
            .map(|line| {
                div()
                    .flex()
                    .gap_3()
                    .text_sm()
                    .child(div().text_color(brand::success()).child("✓"))
                    .child(line.to_string())
                    .into_any_element()
            })
            .collect();
        kept_rows.push(switch_row(
            "storage-trash",
            rules.trash_ignored,
            "Move ignored files to the Trash first",
            ".env and local config go to the Trash before a worktree is cleared, so you can get them back. node_modules and build output are just deleted.",
            None,
            theme,
            cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change_rules(cx, |rules| rules.trash_ignored = on);
            }),
        ));
        page = page.child(section(
            "Always kept",
            "Cleanup never touches these, and checks again just before clearing.".into(),
            card(kept_rows),
        ));

        // Runs and agent history.
        let history_rows = vec![
            switch_row(
                "storage-trim-runs",
                rules.trim_runs,
                &format!("Trim run logs after {}", days(cleanup::RUN_LOG_DAYS)),
                "The records of finished runs and their memory copies. Run numbers aren't reused, and a run whose memory you haven't settled stays.",
                None,
                theme,
                cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.change_rules(cx, |rules| rules.trim_runs = on);
                }),
            ),
            switch_row(
                "storage-trim-mail",
                rules.trim_mail,
                &format!("Clear delivered mail after {}", days(cleanup::MAIL_DAYS)),
                "Messages between bots and to you, once read. Unread mail always stays.",
                None,
                theme,
                cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.change_rules(cx, |rules| rules.trim_mail = on);
                }),
            ),
            switch_row(
                "storage-history",
                rules.delete_history,
                "Delete Claude Code history with a cleared worktree",
                "Its session logs for exactly that folder, in ~/.claude/projects. Can’t be recovered. Codex files its sessions by date, so they stay.",
                Some(format!("Claude {} · Codex {}", human_bytes(usage.claude_history), human_bytes(usage.codex_history))),
                theme,
                cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.change_rules(cx, |rules| rules.delete_history = on);
                }),
            ),
        ];
        page = page.child(section("Runs and agent history", "Loomfox’s own records and the agents’ session logs.".into(), card(history_rows)));

        // Activity.
        let mut activity: Vec<AnyElement> = log
            .iter()
            .rev()
            .take(8)
            .map(|outcome| {
                let when = loomfox_core::time::parse_rfc3339(&outcome.at)
                    .map(|at| loomfox_core::time::ago(at, now))
                    .unwrap_or_default();
                let what = outcome.task.clone().unwrap_or_else(|| {
                    std::path::Path::new(&outcome.path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
                });
                let line = match outcome.outcome.as_str() {
                    "cleared" if !outcome.trashed.is_empty() => {
                        format!("Cleared {what} in {} · moved {} to the Trash", outcome.project, outcome.trashed.len())
                    },
                    "cleared" => format!("Cleared {what} in {}", outcome.project),
                    "kept" => format!("Kept {what}: {}", outcome.reason),
                    _ => format!("Couldn't clear {what}: {}", outcome.reason),
                };
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .child(div().w(px(64.0)).flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(when))
                    .child(div().flex_1().min_w_0().child(line))
                    .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(if outcome.outcome == "cleared" {
                        human_bytes(outcome.bytes)
                    } else {
                        String::new()
                    }))
                    .into_any_element()
            })
            .collect();
        if activity.is_empty() {
            activity.push(div().text_sm().text_color(theme.muted_foreground).child("Nothing cleared yet.").into_any_element());
        }
        let full_log = self.root.as_deref().map(|root| root.join(cleanup::LOG_FILE)).filter(|file| file.is_file());
        if let Some(file) = full_log {
            activity.push(probed(
                "storage-full-log",
                div()
                    .id("storage-full-log")
                    .text_sm()
                    .text_color(brand::apricot())
                    .cursor_pointer()
                    .child("Full log")
                    .on_click(move |_, _, _| crate::shell::organisms::projects::open_text(&file)),
            ).into_any_element());
        }
        page = page.child(section("Activity", "What each cleanup cleared and kept.".into(), card(activity)));
        page.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn rule_row(&self, rule: Rule, title: &str, line: &str, rules: &Rules, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let key = rule.as_str();
        let on = rules.on(rule);
        let toggle = probed(
            format!("storage-rule-{key}"),
            Switch::new(SharedString::from(format!("storage-rule-{key}")), on).on_toggle(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.change_rules(cx, |rules| match rule {
                    Rule::Merged => rules.merged = on,
                    Rule::Cancelled => rules.cancelled = on,
                    Rule::Inactive => rules.inactive = on,
                    Rule::OwnUnchanged => rules.own_unchanged = on,
                });
            })),
        );
        let (n, bytes) = self.clears(rule);
        let kept = self.storage.found.iter().filter(|found| found.rule == Some(rule) && found.keep.is_some() && !found.custom).count();
        let mut matches = if n == 1 { "Matches 1 worktree".to_string() } else { format!("Matches {n} worktrees") };
        if n > 0 {
            matches.push_str(&format!(" · {}", human_bytes(bytes)));
        }
        if kept > 0 {
            matches.push_str(&format!(" · {kept} kept"));
        }
        let showing = self.storage.show == Some(rule);
        let show = (n + kept > 0).then(|| {
            probed(
                format!("storage-show-{key}"),
                div()
                    .id(SharedString::from(format!("storage-show-{key}")))
                    .text_color(brand::apricot())
                    .cursor_pointer()
                    .child(if showing { "Hide" } else { "Show" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.storage.show = if this.storage.show == Some(rule) { None } else { Some(rule) };
                        cx.notify();
                    })),
            )
        });
        let days = (rule == Rule::Inactive).then(|| {
            let then = rules.inactive_then;
            let trigger = div()
                .id("storage-then")
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py(px(2.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .cursor_pointer()
                .child(format!("Then: {}", then.label()))
                .child(icon(CHEVRON_DOWN).size(px(10.0)).text_color(theme.muted_foreground));
            let mut menu = DropdownMenu::new("storage-then-menu", self.storage.then_open)
                .side(Side::Bottom)
                .width(px(160.0))
                .trigger(probed("storage-then", trigger))
                .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                    this.storage.then_open = *open;
                    cx.notify();
                }));
            for option in InactiveThen::ALL {
                menu = menu.item(MenuItem::new(option.label()).checked(then == option).on_select(cx.listener(move |this, _, _, cx| {
                    this.storage.then_open = false;
                    this.change_rules(cx, |rules| rules.inactive_then = option);
                })));
            }
            let what = match then {
                InactiveThen::Archive => "The folder goes; the task and its branch stay.",
                InactiveThen::List => "Listed under its matches; cleanup leaves it until you press Clear.",
            };
            div().flex().flex_wrap().items_center().gap_1().children(DAYS.iter().map(|days| {
                let days = *days;
                let picked = rules.inactive_days == days;
                probed(
                    format!("storage-days-{days}"),
                    div()
                        .id(SharedString::from(format!("storage-days-{days}")))
                        .px_2()
                        .py(px(2.0))
                        .rounded_full()
                        .border_1()
                        .border_color(if picked { brand::fox_orange() } else { theme.border })
                        .text_xs()
                        .cursor_pointer()
                        .child(format!("{days} days"))
                        .on_click(cx.listener(move |this, _, _, cx| this.change_rules(cx, |rules| rules.inactive_days = days))),
                )
            }))
            .child(div().pl_2().child(menu))
            .child(div().pl_2().text_xs().text_color(theme.muted_foreground).child(what))
        });
        div()
            .flex()
            .gap_3()
            .items_start()
            .child(div().pt(px(2.0)).child(toggle))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.to_string())
                            .when(rule == Rule::Merged, |this| {
                                this.child(
                                    div()
                                        .px_2()
                                        .rounded(px(6.0))
                                        .border_1()
                                        .border_color(brand::apricot().opacity(0.4))
                                        .text_xs()
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(brand::apricot())
                                        .child("Recommended"),
                                )
                            }),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).child(line.to_string()))
                    .children(days)
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .text_xs()
                            .font_features(crate::tokens::fonts::numeric())
                            .child(if self.storage.measured.is_some() { matches } else { "Checking…".into() })
                            .when(show.is_some(), |this| this.child("·"))
                            .children(show),
                    )
                    .when(showing, |this| this.child(self.match_list(Some(rule), theme))),
            )
            .into_any_element()
    }

    /// "Clear finished workflow runs": its switch, what it matches, and the runs.
    fn workflow_row(&self, rules: &Rules, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let toggle = probed(
            "storage-rule-workflow_runs",
            Switch::new("storage-rule-workflow_runs", rules.workflow_runs).on_toggle(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change_rules(cx, |rules| rules.workflow_runs = on);
            })),
        );
        let runs = &self.storage.workflows;
        let clears: Vec<&cleanup::WorkflowRun> = runs.iter().filter(|found| found.keep.is_none()).collect();
        let kept = runs.len() - clears.len();
        let bytes: u64 = clears.iter().map(|found| found.bytes).sum();
        let n = clears.len();
        let mut matches = if n == 1 { "Matches 1 run".to_string() } else { format!("Matches {n} runs") };
        if n > 0 {
            matches.push_str(&format!(" · {}", human_bytes(bytes)));
        }
        if kept > 0 {
            matches.push_str(&format!(" · {kept} kept"));
        }
        let showing = self.storage.show_workflows;
        let show = (!runs.is_empty()).then(|| {
            probed(
                "storage-show-workflow_runs",
                div()
                    .id("storage-show-workflow_runs")
                    .text_color(brand::apricot())
                    .cursor_pointer()
                    .child(if showing { "Hide" } else { "Show" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.storage.show_workflows = !this.storage.show_workflows;
                        cx.notify();
                    })),
            )
        });
        let list = showing.then(|| {
            div().flex().flex_col().gap_1().pt_1().children(runs.iter().enumerate().map(|(ix, found)| {
                let what = format!(
                    "{} · {} · {}{}",
                    found.run.workflow,
                    found.run.status.label(),
                    found.run.started.get(..10).unwrap_or_default(),
                    if found.worktree.is_some() { format!(" · {}", human_bytes(found.bytes)) } else { String::new() }
                );
                probed(
                    format!("storage-wf-{ix}"),
                    div()
                        .flex()
                        .gap_2()
                        .text_xs()
                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                        .child(div().flex_1().min_w_0().truncate().child(what))
                        .children(found.keep.clone().map(|keep| div().text_color(theme.muted_foreground).child(format!("Kept: {keep}")))),
                )
            }))
        });
        div()
            .flex()
            .gap_3()
            .items_start()
            .child(div().pt(px(2.0)).child(toggle))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Clear finished workflow runs"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("The workflow run ended (done, failed or stopped) and its tasks are Done or Cancelled. Their worktrees go too."),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .text_xs()
                            .font_features(crate::tokens::fonts::numeric())
                            .child(probed("storage-wf-matches", div().child(if self.storage.measured.is_some() { matches } else { "Checking…".into() })))
                            .when(show.is_some(), |this| this.child("·"))
                            .children(show),
                    )
                    .children(list),
            )
            .into_any_element()
    }

    /// The biggest folders, each with its size and Reveal in Finder.
    fn biggest_list(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let list = div().flex().flex_col().gap_1().pl_2().border_l_1().border_color(theme.border);
        let note = |text: &str| div().text_xs().text_color(theme.muted_foreground).child(text.to_string());
        let folders = match (&self.storage.biggest, self.storage.sizing_biggest) {
            (_, true) | (None, false) => return list.child(note("Measuring…")).into_any_element(),
            (Some(folders), false) if folders.is_empty() => return list.child(note("Nothing on disk yet.")).into_any_element(),
            (Some(folders), false) => folders,
        };
        let root = self.root.clone().unwrap_or_default();
        list.children(folders.iter().enumerate().map(|(ix, folder)| {
            let name = folder.path.strip_prefix(&root).unwrap_or(&folder.path).display().to_string();
            let path = folder.path.clone();
            div()
                .flex()
                .items_center()
                .gap_3()
                .text_xs()
                .child(div().flex_1().min_w_0().truncate().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(name))
                .child(div().flex_none().w(px(64.0)).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(human_bytes(folder.bytes)))
                .child(probed(
                    format!("storage-biggest-reveal-{ix}"),
                    div()
                        .id(SharedString::from(format!("storage-biggest-reveal-{ix}")))
                        .flex_none()
                        .text_color(brand::apricot())
                        .cursor_pointer()
                        .child("Reveal in Finder")
                        .on_click(cx.listener(move |_, _, _, _| crate::shell::organisms::projects::reveal(&path))),
                ))
        }))
        .into_any_element()
    }

    /// The worktrees `rule` fits (every one looked at, with None), each with why it is kept.
    fn match_list(&self, rule: Option<Rule>, theme: &Theme) -> AnyElement {
        let rows: Vec<AnyElement> = self
            .storage
            .found
            .iter()
            .filter(|found| rule.is_none() || found.rule == rule)
            .map(|found| {
                let name = match &found.task {
                    Some(task) => format!("{task} {}", found.title),
                    None => found.title.clone(),
                };
                let verdict = match (&found.rule, &found.keep) {
                    (None, _) => "fits no rule".to_string(),
                    (Some(_), Some(reason)) => format!("kept: {reason}"),
                    (Some(_), None) => "can be cleared".to_string(),
                };
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_xs()
                    .child(div().flex_1().min_w_0().truncate().child(format!("{} · {name}", found.project_name)))
                    .child(div().flex_none().text_color(theme.muted_foreground).child(verdict))
                    .child(div().flex_none().w(px(64.0)).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(human_bytes(found.bytes)))
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pl_2()
            .border_l_1()
            .border_color(theme.border)
            .children(rows)
            .into_any_element()
    }
}

impl Shell {
    fn change_project_rules(&mut self, project: &std::path::Path, cx: &mut Context<Self>, change: impl FnOnce(&mut ProjectRules)) {
        let mut setting = cleanup::project_rules(project);
        change(&mut setting);
        if let Err(error) = cleanup::save_project_rules(project, &setting) {
            self.projects.settings_error = Some(format!("Couldn't save the cleanup setting: {error}"));
        }
        self.refresh_storage(cx);
        cx.notify();
    }

    /// A project's Cleanup row: Use defaults, Off, or its own rules.
    pub(in crate::shell) fn project_cleanup(&self, project: &std::path::Path, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let setting = cleanup::project_rules(project);
        let global = self.cleanup_rules();
        let choice = |mode: ProjectMode, label: &'static str, key: &'static str, cx: &mut Context<Self>| {
            let picked = setting.mode == mode;
            let path = project.to_path_buf();
            probed(
                format!("ps-cleanup-{key}"),
                div()
                    .id(SharedString::from(format!("ps-cleanup-{key}")))
                    .px_3()
                    .py(px(4.0))
                    .rounded_full()
                    .border_1()
                    .border_color(if picked { brand::fox_orange() } else { theme.border })
                    .text_sm()
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let global = this.cleanup_rules();
                        this.change_project_rules(&path, cx, |setting| {
                            // Custom starts from the Loomfox-wide rules the first time.
                            if mode == ProjectMode::Custom && setting.mode != ProjectMode::Custom {
                                *setting = ProjectRules::custom_from(&global);
                            }
                            setting.mode = mode;
                        });
                    })),
            )
        };
        let choices = div()
            .flex()
            .gap_2()
            .child(choice(ProjectMode::Default, "Use defaults", "default", cx))
            .child(choice(ProjectMode::Off, "Off", "off", cx))
            .child(choice(ProjectMode::Custom, "Custom", "custom", cx));
        let line = match setting.mode {
            ProjectMode::Default => {
                let on: Vec<&str> = Rule::ALL.iter().filter(|rule| global.on(**rule)).map(|rule| rule_name(*rule)).collect();
                if on.is_empty() {
                    "Follows Settings › Storage, where every rule is off.".to_string()
                } else {
                    format!("Follows Settings › Storage: clears {}.", on.join(", "))
                }
            },
            ProjectMode::Off => "Nothing in this project is cleared, whatever Storage says.".into(),
            ProjectMode::Custom => "Only these rules, for this project.".into(),
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(choices)
            .child(div().text_xs().text_color(theme.muted_foreground).child(line));
        if setting.mode == ProjectMode::Custom {
            for rule in Rule::ALL {
                let path = project.to_path_buf();
                let id = format!("ps-cleanup-rule-{}", rule.as_str());
                let label = match rule {
                    Rule::Inactive => format!("Clear {} after {} days", rule_name(rule), setting.inactive_days),
                    _ => format!("Clear {}", rule_name(rule)),
                };
                body = body.child(
                    div().flex().items_center().gap_3().text_sm().child(probed(
                        id.clone(),
                        Switch::new(SharedString::from(id), setting.on(rule)).on_toggle(cx.listener(move |this, on: &bool, _, cx| {
                            let on = *on;
                            this.change_project_rules(&path, cx, |setting| setting.set(rule, on));
                        })),
                    ))
                    .child(label),
                );
            }
        }
        body.into_any_element()
    }
}

/// "cleared 4 worktrees and freed 1.9 GB", for the Last run line.
/// "1 day", "90 days".
fn days(n: u64) -> String {
    crate::shell::molecules::foxes::plural(n as usize, "day", "days")
}

fn last_run_did(run: &LastRun) -> String {
    match run.cleared {
        0 => "cleared nothing".into(),
        1 => format!("cleared 1 worktree and freed {}", human_bytes(run.bytes)),
        n => format!("cleared {n} worktrees and freed {}", human_bytes(run.bytes)),
    }
}

fn rule_name(rule: Rule) -> &'static str {
    match rule {
        Rule::Merged => "worktrees of merged tasks",
        Rule::Cancelled => "worktrees of cancelled tasks",
        Rule::Inactive => "inactive worktrees",
        Rule::OwnUnchanged => "your own unchanged worktrees",
    }
}

pub(in crate::shell) fn switch_row(
    id: &'static str,
    on: bool,
    title: &str,
    line: &str,
    side: Option<String>,
    theme: &Theme,
    toggle: impl Fn(&bool, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .gap_3()
        .items_start()
        .child(div().pt(px(2.0)).child(probed(id, Switch::new(id, on).on_toggle(toggle))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
                .child(div().text_xs().text_color(theme.muted_foreground).child(line.to_string())),
        )
        .children(side.map(|side| div().flex_none().text_xs().text_color(theme.muted_foreground).child(side)))
        .into_any_element()
}
