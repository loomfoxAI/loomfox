//! The update card, bottom left above the footer (see [`crate::update`]): build progress while
//! `scripts/bundle-macos.sh` runs, "Update Available" once a new build is in the bundle,
//! "Restarting…" after Update.

use std::time::Duration;

use gpui::{Animation, AnimationExt, AnyElement, Context, Div, FontWeight, Window, div, prelude::*, px, relative};

use crate::shell::Shell;
use crate::tokens::brand;
use crate::tokens::icons::{CIRCLE_ALERT, X, icon};
use crate::shell::organisms::markdown::MarkdownView;
use crate::tabs::Tab;
use crate::tokens::theme::Theme;
use crate::update::{self, Available, Stage, Status};

/// The progress file is cheap to read; poll it often so the bar moves.
const STATUS_POLL: Duration = Duration::from_millis(700);
/// How long to wait for this process to quit after Update before saying it couldn't.
const QUIT_WAIT: Duration = Duration::from_secs(6);

/// What the card is showing about updates.
pub(in crate::shell) struct UpdateState {
    /// A different build is in the bundle.
    pub ready: Option<Available>,
    /// The bundle script's progress for the next build.
    pub progress: Option<Status>,
    /// The build whose Update Available card was closed with ×; it stays hidden.
    pub dismissed: Option<String>,
    /// The build whose progress card was closed with ×: it shows as a chip in the footer
    /// instead (and, if it fails, not at all). Its Update Available card still shows.
    pub hidden_progress: Option<String>,
    /// The bundle this app runs from and its executable at startup, to look for a new build as
    /// soon as the bundle script finishes.
    pub watched: Option<(std::path::PathBuf, Option<update::ExeId>)>,
    pub restarting: bool,
    pub error: Option<String>,
    /// The bar's animation: from, to (overall 0.0 to 1.0, never lower than before for the same
    /// build) and a run number that restarts it.
    pub bar: (f32, f32, usize),
}

impl UpdateState {
    pub fn new() -> Self {
        Self {
            ready: None,
            progress: None,
            dismissed: None,
            hidden_progress: None,
            watched: None,
            restarting: false,
            error: None,
            bar: (0.0, 0.0, 0),
        }
    }

    /// Overall progress for a build: building is 0 to 90 %, packaging 90 to 95, installing 95 to
    /// 100. None while the build's size is unknown (its first build).
    fn overall(status: &Status) -> Option<f32> {
        match status.stage {
            Stage::Building => status.fraction().map(|fraction| fraction * 0.9),
            Stage::Bundling => Some(0.9),
            Stage::Installing => Some(0.95),
            Stage::Ready => Some(1.0),
            Stage::Failed => None,
        }
    }

    /// Whether the card for the build in progress was closed (its chip shows in the footer).
    fn progress_hidden(&self) -> bool {
        self.progress.as_ref().is_some_and(|status| self.hidden_progress.as_deref() == Some(status.build_id.as_str()))
    }

    /// Takes `found` as the build to offer, unless its card was closed. Whether that changed.
    fn offer(&mut self, found: Option<Available>) -> bool {
        let found = found.filter(|found| self.dismissed.as_deref() != Some(found.id.as_str()));
        if found == self.ready {
            return false;
        }
        self.ready = found;
        true
    }

    /// ×: an Update Available card stays closed for its build; a progress card becomes the
    /// footer chip.
    fn hide(&mut self, build_id: String) {
        if self.ready.as_ref().is_some_and(|ready| ready.id == build_id) {
            self.ready = None;
            self.dismissed = Some(build_id);
        } else {
            self.hidden_progress = Some(build_id);
        }
    }
}

impl Shell {
    /// Polls the bundle this process runs from (when there is one) and the progress file.
    pub(in crate::shell) fn watch_for_updates(&mut self, cx: &mut Context<Self>) {
        let Some(bundle) = update::bundle() else { return };
        let started = update::ExeId::of(&update::bundle_exe(&bundle));
        self.updates.watched = Some((bundle.clone(), started));
        let interval = update::poll_interval();
        let plist_bundle = bundle.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let bundle = plist_bundle.clone();
                let found = cx.background_executor().spawn(async move { update::check(&bundle, started) }).await;
                if this.update(cx, |this, cx| this.offer_update(found, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let Some(status_path) = update::status_path() else { return };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STATUS_POLL).await;
                let (path, bundle) = (status_path.clone(), bundle.clone());
                let status = cx
                    .background_executor()
                    .spawn(async move { update::read_status(&path, &bundle, update::now()) })
                    .await;
                if this.update(cx, |this, cx| this.show_progress(status, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Shows the ready card for `found`, unless it is the build the card was closed for.
    pub fn offer_update(&mut self, found: Option<Available>, cx: &mut Context<Self>) {
        if !self.updates.offer(found) {
            return;
        }
        if let Some(found) = &self.updates.ready
            && std::env::var_os("LOOMFOX_LOG_UPDATE").is_some()
        {
            eprintln!("loomfox: update available {} (running {})", found.id, update::BUILD_ID);
        }
        cx.notify();
        // Dev: `LOOMFOX_UPDATE_AUTO=1` presses Update as soon as the card shows, for checking the
        // relaunch without a mouse.
        if self.updates.ready.is_some() && std::env::var_os("LOOMFOX_UPDATE_AUTO").is_some() {
            self.apply_update(cx);
        }
    }

    /// Shows the bundle script's progress. A failed build whose card was closed stays hidden.
    pub fn show_progress(&mut self, status: Option<Status>, cx: &mut Context<Self>) {
        let state = &mut self.updates;
        let status = status.filter(|status| {
            status.stage != Stage::Failed || state.hidden_progress.as_deref() != Some(status.build_id.as_str())
        });
        if status == state.progress {
            return;
        }
        // The script is done (the file says ready, which reads as nothing): look at the bundle
        // now rather than at the next poll.
        let finished = status.is_none() && state.progress.as_ref().is_some_and(|status| status.stage != Stage::Failed);
        let same_build = status.as_ref().map(|s| &s.build_id) == state.progress.as_ref().map(|s| &s.build_id);
        let target = status.as_ref().and_then(UpdateState::overall);
        match target {
            // The bar never moves back within one build.
            Some(target) if same_build && target <= state.bar.1 => {},
            Some(target) => {
                let from = if same_build { state.bar.1 } else { 0.0 };
                state.bar = (from, target, state.bar.2 + 1);
            },
            None => {},
        }
        if std::env::var_os("LOOMFOX_LOG_UPDATE").is_some() {
            let stage = status.as_ref().map(|status| format!("{:?} {}/{}", status.stage, status.done, status.total));
            eprintln!("loomfox: update progress {}", stage.as_deref().unwrap_or("done"));
        }
        state.progress = status;
        cx.notify();
        if finished {
            self.check_bundle_now(cx);
        }
    }

    fn check_bundle_now(&mut self, cx: &mut Context<Self>) {
        let Some((bundle, started)) = self.updates.watched.clone() else { return };
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { update::check(&bundle, started) }).await;
            let _ = this.update(cx, |this, cx| this.offer_update(found, cx));
        })
        .detach();
    }

    /// For the screenshot check: the card as it is between Update and quitting.
    #[cfg(feature = "screenshot")]
    pub fn show_restarting(&mut self, cx: &mut Context<Self>) {
        self.updates.restarting = true;
        cx.notify();
    }

    /// ×: hides the card for `build_id` until a different build comes along.
    pub fn hide_update_card(&mut self, build_id: String, cx: &mut Context<Self>) {
        self.updates.hide(build_id);
        cx.notify();
    }

    pub(in crate::shell) fn open_release_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(available) = self.updates.ready.clone() else { return };
        let mono = self.mono.clone();
        let task = cx.background_executor().spawn(async move { update::release_notes(&available) });
        cx.spawn_in(window, async move |this, cx| {
            let text = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let view = cx.new(|cx| MarkdownView::read_only(&t!("update.release_notes"), text, mono, window, cx));
                this.open_view_tab(Tab::Markdown(view), window, cx);
            });
        })
        .detach();
    }

    fn open_update_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(status) = update::status_path() {
            self.open_file(update::log_path(&status), window, cx);
        }
    }

    /// Update: "Restarting…" is drawn first, then a detached shell waits for this process to exit
    /// and opens the bundle again, and this process quits.
    pub(in crate::shell) fn apply_update(&mut self, cx: &mut Context<Self>) {
        let Some(bundle) = self.updates.ready.as_ref().and_then(|update| update.bundle.clone()) else { return };
        self.updates.restarting = true;
        self.updates.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            // Let "Restarting…" reach the screen.
            cx.background_executor().timer(Duration::from_millis(150)).await;
            if std::env::var_os("LOOMFOX_LOG_UPDATE").is_some() {
                eprintln!("loomfox: relaunching {} (pid {})", bundle.display(), std::process::id());
            }
            let relaunched = update::relaunch(&bundle);
            let _ = this.update(cx, |this, cx| match relaunched {
                Ok(()) => cx.quit(),
                Err(error) => {
                    this.updates.restarting = false;
                    this.updates.error = Some(t!("update.couldnt_relaunch", error = error).into_owned());
                    cx.notify();
                },
            });
            // Still here: something (a dialog, a stuck task) kept the app from quitting.
            cx.background_executor().timer(QUIT_WAIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.updates.restarting {
                    this.updates.restarting = false;
                    this.updates.error =
                        Some(t!("update.couldnt_quit").into_owned());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(in crate::shell) fn update_card(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = &self.updates;
        let muted = theme.muted_foreground;
        if state.restarting {
            return Some(
                card(theme)
                    .child(header(None, &t!("update.restarting"), None, theme, cx))
                    .child(line(&t!("update.restarting_line"), theme))
                    .child(track(None, 6.0, theme))
                    .into_any_element(),
            );
        }
        // A ready build is the top bar's to tell (the bell's App row and its toast); the card
        // comes back only when restarting into it failed, to say why.
        if let Some(available) = state.ready.as_ref().filter(|_| state.error.is_some()) {
            return Some(
                card(theme)
                    .child(header(None, &t!("update.available"), Some(available.id.clone()), theme, cx))
                    .child(div().text_sm().child(t!("update.is_ready", name = build_name(&available.id))))
                    // The session host keeps the tabs' programs running while the app restarts.
                    .child(line(&t!("update.restart_note"), theme))
                    .child(
                        link("update-notes", t!("update.release_notes").into(), theme)
                            .on_click(cx.listener(|this, _, window, cx| this.open_release_notes(window, cx))),
                    )
                    .when_some(state.error.clone(), |this, error| this.child(line(&error, theme)))
                    .child(
                        // A full-width light button, as in Orca's card.
                        div()
                            .id("update-apply")
                            .h(px(36.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.0))
                            .bg(gpui::rgb(0xECECEC))
                            .text_sm()
                            .text_color(gpui::rgb(0x111111))
                            .font_weight(FontWeight::MEDIUM)
                            .child(t!("update.update"))
                            .when(available.bundle.is_some(), |this| {
                                this.cursor_pointer()
                                    .hover(|style| style.bg(gpui::rgb(0xFFFFFF)))
                                    .on_click(cx.listener(|this, _, _, cx| this.apply_update(cx)))
                            })
                            .when(available.bundle.is_none(), |this| this.opacity(0.6)),
                    )
                    .into_any_element(),
            );
        }
        if let Some(status) = state.progress.as_ref().filter(|_| !state.progress_hidden()) {
            let id = Some(status.build_id.clone());
            if status.stage == Stage::Failed {
                let alert = icon(CIRCLE_ALERT).size(px(15.0)).text_color(theme.destructive).into_any_element();
                return Some(
                    card(theme)
                        .child(header(Some(alert), &t!("update.failed"), id, theme, cx))
                        .when(!status.message.is_empty(), |this| {
                            this.child(
                                div()
                                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                    .text_xs()
                                    .text_color(muted)
                                    .line_clamp(2)
                                    .child(status.message.clone()),
                            )
                        })
                        .child(
                            link("update-log", t!("update.show_log").into(), theme)
                                .on_click(cx.listener(|this, _, window, cx| this.open_update_log(window, cx))),
                        )
                        .into_any_element(),
                );
            }
            let name = build_name(&status.build_id);
            let (title, sentence) = match status.stage {
                Stage::Building => (t!("update.building"), t!("update.building_line", name = name)),
                Stage::Bundling => (t!("update.packaging"), t!("update.packaging_line")),
                _ => (t!("update.installing"), t!("update.installing_line")),
            };
            // Only ever the crate being compiled.
            let compiling = match status.stage {
                Stage::Building => status
                    .message
                    .strip_prefix("Compiling ")
                    .filter(|name| {
                        !name.is_empty() && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
                    })
                    .map(|name| t!("update.compiling", name = name).into_owned()),
                _ => None,
            }
            .unwrap_or_default();
            let known = UpdateState::overall(status).is_some();
            return Some(
                card(theme)
                    .child(header(None, &title, id, theme, cx))
                    .child(line(&sentence, theme))
                    .child(progress(known.then_some(state.bar), known.then_some(state.bar.1), &compiling, theme))
                    .into_any_element(),
            );
        }
        None
    }

    /// "Updating 63%" in the footer while the card for a build in progress is closed; clicking it
    /// opens the card again.
    pub(in crate::shell) fn update_chip(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = &self.updates;
        if !state.progress_hidden() {
            return None;
        }
        let known = state.progress.as_ref().and_then(UpdateState::overall).is_some();
        let label =
            if known { t!("update.updating_pct", pct = (state.bar.1 * 100.0).round() as u32).into_owned() } else { t!("update.updating").into_owned() };
        Some(
            div()
                .id("update-chip")
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(22.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|style| style.bg(brand::panel_raised()))
                .child(div().text_color(theme.foreground).child(label))
                .child(div().w(px(40.0)).child(track(known.then_some(state.bar), 4.0, theme)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.updates.hidden_progress = None;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }
}

/// "Loomfox 0.1.0 (ab12cd3)".
fn build_name(build_id: &str) -> String {
    match update::sha(build_id) {
        Some(sha) => format!("Loomfox {} ({sha})", update::version(build_id)),
        None => format!("Loomfox {}", update::version(build_id)),
    }
}

/// The card: 320 px wide in every stage, a step lighter than the app.
fn card(theme: &Theme) -> gpui::Stateful<Div> {
    div()
        .on_children_prepainted(|bounds, _, _| crate::probe::record_all("update-card-", &bounds))
        .id("update-card")
        .absolute()
        .left(px(12.0))
        .bottom(px(44.0))
        .w(px(320.0))
        .p_4()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .rounded(px(12.0))
        .bg(brand::panel_raised())
        .border_1()
        .border_color(theme.border)
        .shadow_md()
        .occlude()
}

/// The title (with an optional icon) and, for a build, ×.
fn header(
    leading: Option<AnyElement>,
    title: &str,
    build_id: Option<String>,
    theme: &Theme,
    cx: &mut Context<Shell>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .h(px(20.0))
        .children(leading)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_string()),
        )
        .when_some(build_id, |this, build_id| {
            this.child(
                div()
                    .id("update-close")
                    .flex_none()
                    .size(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.secondary))
                    .child(icon(X).size(px(14.0)).text_color(theme.muted_foreground))
                    .on_click(cx.listener(move |this, _, _, cx| this.hide_update_card(build_id.clone(), cx))),
            )
        })
}

fn line(text: &str, theme: &Theme) -> Div {
    div().text_sm().text_color(theme.muted_foreground).child(text.to_string())
}

fn link(id: &'static str, label: gpui::SharedString, theme: &Theme) -> gpui::Stateful<Div> {
    div().id(id).text_sm().underline().cursor_pointer().text_color(theme.foreground).child(label)
}

/// The full-width bar and, under it, what is compiling and the percentage.
fn progress(bar: Option<(f32, f32, usize)>, percent: Option<f32>, compiling: &str, theme: &Theme) -> Div {
    div().flex().flex_col().gap(px(6.0)).child(track(bar, 6.0, theme)).child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(16.0))
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().min_w_0().truncate().child(compiling.to_string()))
            .when_some(percent, |this, percent| {
                // Tabular figures, so the number doesn't jitter as it counts.
                this.child(
                    div()
                        .flex_none()
                        .font_family(crate::tokens::fonts::SANS)
                        .font_features(gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])))
                        .child(format!("{}%", (percent * 100.0).round() as u32)),
                )
            }),
    )
}

/// A track `height` px tall: filled to the bar's target (animated from where it was), or a
/// sliding segment when the total is unknown.
fn track(bar: Option<(f32, f32, usize)>, height: f32, theme: &Theme) -> Div {
    let track = div().relative().w_full().h(px(height)).rounded(px(height / 2.0)).overflow_hidden().bg(theme.border);
    let fill = div().absolute().top_0().bottom_0().left_0().rounded(px(height / 2.0)).bg(brand::fox_orange());
    match bar {
        Some((from, to, run)) => track.child(fill.with_animation(
            ("update-fill", run),
            Animation::new(Duration::from_millis(200)).with_easing(gpui::ease_in_out),
            move |this, t| this.w(relative((from + (to - from) * t).clamp(0.0, 1.0))),
        )),
        None => track.child(fill.w(relative(0.3)).with_animation(
            "update-indeterminate",
            Animation::new(Duration::from_millis(1200)).repeat().with_easing(gpui::ease_in_out),
            |this, t| this.left(relative(-0.3 + 1.3 * t)),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(stage: Stage, done: u64, total: u64) -> Status {
        Status { stage, done, total, message: String::new(), build_id: "0.1.0+f607022".into() }
    }

    #[test]
    fn overall_progress_spans_every_stage_in_order() {
        assert_eq!(UpdateState::overall(&status(Stage::Building, 0, 0)), None);
        let half = UpdateState::overall(&status(Stage::Building, 50, 100)).unwrap();
        assert!((half - 0.45).abs() < 1e-6);
        assert_eq!(UpdateState::overall(&status(Stage::Building, 100, 100)), Some(0.9));
        assert_eq!(UpdateState::overall(&status(Stage::Bundling, 0, 0)), Some(0.9));
        assert_eq!(UpdateState::overall(&status(Stage::Installing, 0, 0)), Some(0.95));
        assert_eq!(UpdateState::overall(&status(Stage::Failed, 0, 0)), None);
    }

    #[test]
    fn closing_the_progress_card_keeps_the_update_offer() {
        let mut state = UpdateState::new();
        state.progress = Some(status(Stage::Building, 10, 100));
        state.hide("0.1.0+f607022".into());
        assert!(state.progress_hidden());
        let available = Available { id: "0.1.0+f607022".into(), version: "0.1.0".into(), bundle: None, source: None };
        assert!(state.offer(Some(available.clone())));
        assert!(state.ready.is_some());
        // Closing Update Available hides that build for good.
        state.hide("0.1.0+f607022".into());
        assert!(state.ready.is_none());
        assert!(!state.offer(Some(available)));
        assert!(state.ready.is_none());
    }

    #[test]
    fn build_names_show_version_and_commit() {
        assert_eq!(build_name("0.1.0+f607022"), "Loomfox 0.1.0 (f607022)");
        assert_eq!(build_name("0.1.0+f607022.dirty"), "Loomfox 0.1.0 (f607022)");
        assert_eq!(build_name("0.1.0"), "Loomfox 0.1.0");
    }
}
