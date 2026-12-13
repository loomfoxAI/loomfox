//! Clone from GitHub before GitHub is connected: the Connect GitHub panel (`gh auth login --web`
//! with its one-time code), Install with Homebrew when gh is missing, "Found a GitHub sign-in on
//! this Mac" with Use it (the globe's `github = "gh"` consent), and a public URL clone that needs
//! no account. Which of these shows comes from `loomfox_core::github::check`.

use std::io::{Read, Write};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, mpsc};

use gpui::{AnyElement, ClipboardItem, Context, FontWeight, div, prelude::*, px};
use loomfox_core::github::{self, Access};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, COPY, DOWNLOAD, EXTERNAL_LINK, GITHUB, icon};
use crate::tokens::theme::Theme;

/// A `gh auth login --web` on its way.
pub(in crate::shell) struct LoginRun {
    /// The one-time code and the page to enter it on, once gh printed them.
    pub code: Option<(String, String)>,
    child: Arc<Mutex<Option<Child>>>,
}

/// What the sign-in reports while it runs.
enum Said {
    Line(String),
    Done(Result<(), String>),
}

/// The page gh's own download instructions live on.
const GH_SITE: &str = "https://cli.github.com";

impl Shell {
    /// The globe Clone from GitHub asks about: the active one, else the company's.
    pub(in crate::shell) fn clone_globe(&self) -> Option<std::path::PathBuf> {
        self.active_globe()
            .map(|globe| globe.path.clone())
            .or_else(|| Some(self.current_company()?.path.parent()?.parent()?.to_path_buf()))
    }

    /// Opens `url` in the browser (not in screenshot runs, which must not leave the machine).
    pub(in crate::shell) fn open_in_browser(&self, url: &str, cx: &mut Context<Self>) {
        if cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_SCREENSHOT").is_some() {
            return;
        }
        cx.open_url(url);
    }

    /// Connect GitHub: runs gh's device sign-in, shows its code, opens its page, and reads the
    /// list once it succeeds.
    fn start_login(&mut self, cx: &mut Context<Self>) {
        let Some(gh) = loomfox_core::pr::gh() else { return };
        let spawned = loomfox_core::platform::command(gh)
            .args(github::LOGIN_ARGS)
            // gh would open the page itself after Enter; Loomfox opens it once, below.
            .env("GH_BROWSER", "true")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                self.projects.clone.error = Some(format!("Couldn't run gh: {error}"));
                cx.notify();
                return;
            },
        };
        let (sender, receiver) = mpsc::channel::<Said>();
        let mut stdin = child.stdin.take();
        let outputs = [child.stdout.take().map(|out| Box::new(out) as Box<dyn Read + Send>), child.stderr.take().map(|err| Box::new(err) as Box<dyn Read + Send>)];
        for output in outputs.into_iter().flatten() {
            let sender = sender.clone();
            std::thread::spawn(move || {
                let mut output = output;
                let mut line = Vec::new();
                let mut byte = [0u8; 1];
                while output.read(&mut byte).unwrap_or(0) == 1 {
                    if byte[0] == b'\n' {
                        let _ = sender.send(Said::Line(String::from_utf8_lossy(&line).trim().to_string()));
                        line.clear();
                    } else {
                        line.push(byte[0]);
                    }
                }
                if !line.is_empty() {
                    let _ = sender.send(Said::Line(String::from_utf8_lossy(&line).trim().to_string()));
                }
            });
        }
        let child = Arc::new(Mutex::new(Some(child)));
        {
            let child = child.clone();
            std::thread::spawn(move || {
                // Waits without holding the lock, so Cancel can kill it.
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    let mut held = child.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    let Some(running) = held.as_mut() else { return };
                    match running.try_wait() {
                        Ok(Some(status)) => {
                            held.take();
                            let _ = sender.send(Said::Done(if status.success() { Ok(()) } else { Err(String::new()) }));
                            return;
                        },
                        Ok(None) => {},
                        Err(error) => {
                            let _ = sender.send(Said::Done(Err(error.to_string())));
                            return;
                        },
                    }
                }
            });
        }
        self.projects.clone.error = None;
        self.projects.clone.login = None;
        self.projects.clone.signing_in = Some(LoginRun { code: None, child });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut said = String::new();
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
                let mut done = None;
                loop {
                    match receiver.try_recv() {
                        Ok(Said::Line(line)) => {
                            said.push_str(&line);
                            said.push('\n');
                        },
                        Ok(Said::Done(result)) => done = Some(result),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => break,
                    }
                }
                let keep = this.update(cx, |this, cx| {
                    let Some(run) = this.projects.clone.signing_in.as_mut() else { return false };
                    if run.code.is_none()
                        && let Some((code, url)) = github::device_code(&said)
                    {
                        run.code = Some((code, url.clone()));
                        // gh waits for Enter before polling GitHub.
                        if let Some(stdin) = stdin.as_mut() {
                            let _ = stdin.write_all(b"\n");
                        }
                        this.open_in_browser(&url, cx);
                    }
                    match done.take() {
                        Some(Ok(())) => {
                            this.projects.clone.signing_in = None;
                            // Connecting from here is the consent to use the sign-in.
                            if let Some(globe) = this.clone_globe() {
                                let _ = github::consent(&globe);
                            }
                            this.load_clone_list(None, cx);
                            false
                        },
                        Some(Err(error)) => {
                            this.projects.clone.signing_in = None;
                            let said = said.lines().rfind(|line| !line.is_empty()).unwrap_or_default().to_string();
                            let reason = if error.is_empty() { said } else { error };
                            this.projects.clone.error =
                                Some(if reason.is_empty() { "GitHub sign-in didn't finish.".into() } else { format!("GitHub sign-in didn't finish: {reason}") });
                            cx.notify();
                            false
                        },
                        None => {
                            cx.notify();
                            true
                        },
                    }
                });
                if !keep.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Cancel on a sign-in: stops gh.
    pub(in crate::shell) fn cancel_login(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.projects.clone.signing_in.take() {
            let mut held = run.child.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(mut child) = held.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        cx.notify();
    }

    /// Use it: this globe uses gh's sign-in from now on.
    fn use_gh_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(globe) = self.clone_globe() else { return };
        match github::consent(&globe) {
            Ok(()) => self.load_clone_list(None, cx),
            Err(error) => {
                self.projects.clone.error = Some(error);
                cx.notify();
            },
        }
    }

    /// Install with Homebrew: `brew install gh`, then looks again.
    fn install_gh(&mut self, cx: &mut Context<Self>) {
        let Some(brew) = github::brew() else { return };
        self.projects.clone.installing = true;
        self.projects.clone.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let output = loomfox_core::platform::command(brew).args(["install", "gh"]).output().map_err(|error| error.to_string())?;
            if output.status.success() {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).lines().rfind(|line| !line.trim().is_empty()).unwrap_or("brew failed").to_string())
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.projects.clone.installing = false;
                match result {
                    Ok(()) => this.load_clone_list(None, cx),
                    Err(error) => {
                        this.projects.clone.error = Some(format!("Homebrew couldn't install gh: {error}"));
                        cx.notify();
                    },
                }
            });
        })
        .detach();
    }

    /// The dialog's body while GitHub isn't connected.
    pub(in crate::shell) fn connect_body(&self, access: &Access, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.projects.clone;
        let button = |id: &'static str, text: &'static str, primary: bool, glyph: Option<&'static [u8]>| {
            let ink = if primary { theme.background } else { theme.foreground };
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(16.0))
                .h(px(40.0))
                .rounded_full()
                .border_1()
                .cursor_pointer()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .when(primary, |this| this.bg(brand::cream()).border_color(brand::cream()).text_color(theme.background))
                .when(!primary, |this| this.border_color(theme.border).text_color(theme.foreground).hover(|s| s.bg(brand::panel_raised())))
                .children(glyph.map(|glyph| icon(glyph).size(px(14.0)).text_color(ink)))
                .child(text)
        };
        let tick = |text: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_sm()
                .child(icon(CHECK).size(px(13.0)).text_color(brand::ready()))
                .child(text)
        };
        let muted = |text: String| div().text_sm().text_color(theme.muted_foreground).child(text);

        // The panel: what Connect does, or the sign-in under way, or how to get gh.
        let action: AnyElement = match (access, &form.signing_in) {
            (Access::Missing, _) => {
                let mut row = div().flex().flex_wrap().items_center().gap(px(10.0));
                if github::brew().is_some() {
                    let label = if form.installing { "Installing gh…" } else { "Install with Homebrew" };
                    row = row.child(probed(
                        "clone-install-gh",
                        button("clone-install-gh", label, true, Some(DOWNLOAD)).on_click(cx.listener(|this, _, _, cx| {
                            if !this.projects.clone.installing {
                                this.install_gh(cx);
                            }
                        })),
                    ));
                }
                row.child(probed(
                    "clone-gh-site",
                    button("clone-gh-site", "cli.github.com", false, Some(EXTERNAL_LINK)).on_click(cx.listener(|this, _, _, cx| {
                        this.open_in_browser(GH_SITE, cx);
                    })),
                ))
                .into_any_element()
            },
            (_, Some(run)) => match &run.code {
                Some((code, url)) => {
                    let copy = code.clone();
                    let page = url.clone();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .px(px(14.0))
                                        .py(px(6.0))
                                        .rounded(px(8.0))
                                        .border_1()
                                        .border_color(theme.border)
                                        .bg(theme.background)
                                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                        .text_size(px(20.0))
                                        .font_weight(FontWeight::BOLD)
                                        .child(code.clone()),
                                )
                                .child(probed(
                                    "clone-copy-code",
                                    button("clone-copy-code", "Copy code", false, Some(COPY)).on_click(cx.listener(
                                        move |_, _, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())),
                                    )),
                                ))
                                .child(probed(
                                    "clone-open-page",
                                    button("clone-open-page", "Open github.com", false, Some(EXTERNAL_LINK)).on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_in_browser(&page, cx);
                                    })),
                                )),
                        )
                        .child(muted(format!("Waiting for GitHub… Enter the code at {}", url.trim_start_matches("https://"))))
                        .into_any_element()
                },
                None => muted("Starting GitHub sign-in…".into()).into_any_element(),
            },
            _ => div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .child(probed(
                    "clone-connect",
                    button("clone-connect", "Connect GitHub", true, Some(GITHUB))
                        .on_click(cx.listener(|this, _, _, cx| this.start_login(cx))),
                ))
                .child(div().flex_1().min_w_0().text_xs().text_color(theme.muted_foreground).child("Shows a one-time code, then opens github.com in your browser"))
                .into_any_element(),
        };
        let (title, line): (&str, &str) = match access {
            Access::Missing => (
                "Install GitHub CLI to see your repositories",
                "Loomfox signs in through GitHub CLI (gh), which isn't on this Mac yet. Once it is, Connect GitHub lists your repos and clones them.",
            ),
            _ => (
                "Connect GitHub to see your repositories",
                "Loomfox signs in through GitHub CLI (gh), then lists your repos and clones them. Your bots push branches and open pull requests with the same sign-in.",
            ),
        };
        let panel = div()
            .flex()
            .gap(px(16.0))
            .p(px(18.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_none()
                    .size(px(44.0))
                    .rounded(px(10.0))
                    .bg(brand::cream())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(GITHUB).size(px(24.0)).text_color(theme.background)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(div().text_size(px(15.0)).font_weight(FontWeight::BOLD).text_color(brand::cream()).child(title))
                    .child(muted(line.to_string()))
                    .when(!matches!(access, Access::Missing), |this| {
                        this.child(tick("Access is whatever gh grants: every repo your account can reach"))
                            .child(tick("One sign-in, shared by your terminal and Loomfox"))
                    })
                    .child(div().pt(px(6.0)).child(action)),
            );

        // Or a public repository by URL: plain git, no account.
        let url_row = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(muted("Clone a public repo by URL, no account needed".into()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(40.0))
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .rounded(px(9.0))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background)
                            .child(crate::shell::templates::companies::probed_wide("clone-url", div().w_full().child(form.url.clone()))),
                    )
                    .child(probed(
                        "clone-url-go",
                        button("clone-url-go", "Clone", false, None).on_click(cx.listener(|this, _, window, cx| {
                            let url = this.projects.clone.url.read(cx).text().trim().to_string();
                            this.clone_url(url, window, cx);
                        })),
                    )),
            );
        let found = match access {
            Access::Found(login) => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme.border)
                    .child(div().flex_none().size(px(7.0)).rounded_full().bg(brand::ready()))
                    .child(div().text_sm().child("Found a GitHub sign-in on this Mac"))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(theme.muted_foreground).child(format!("(gh · {login})")))
                    .child(probed(
                        "clone-use-it",
                        button("clone-use-it", "Use it", false, None).on_click(cx.listener(|this, _, _, cx| this.use_gh_sign_in(cx))),
                    )),
            ),
            _ => None,
        };
        let or = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(div().flex_1().h(px(1.0)).bg(theme.border))
            .child(div().text_xs().text_color(theme.muted_foreground).child("or"))
            .child(div().flex_1().h(px(1.0)).bg(theme.border));
        // What can still go wrong, said before it does.
        // The org is the pasted URL's (or the one picked in the list); with neither, no name.
        let pasted = loomfox_core::pr::github_repo(self.projects.clone.url.read(cx).text().trim());
        let org = pasted.as_deref().and_then(|repo| repo.split_once('/')).map(|(owner, _)| owner.to_string()).or_else(|| form.owner.clone());
        let notes = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .pt(px(14.0))
            .border_t_1()
            .border_color(theme.border)
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child("If something goes wrong"))
            .child(org_note(org.as_deref()));
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(panel)
            .child(or)
            .child(url_row)
            .children(found)
            .when_some(form.error.clone(), |this, error| this.child(crate::shell::organisms::tasks::error_box(error, theme)))
            .child(notes)
            .into_any_element()
    }
}

/// What to do when an org is missing after connecting: its owners approve GitHub CLI for it.
fn org_note(org: Option<&str>) -> String {
    match org {
        Some(org) => format!("\u{b7} {org} isn\u{2019}t listed after connecting: ask an owner of {org} on GitHub to approve GitHub CLI for it."),
        None => "\u{b7} Your org isn\u{2019}t listed after connecting: ask one of its owners on GitHub to approve GitHub CLI for it.".into(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_org_note_names_the_pasted_org_not_the_company() {
        assert!(super::org_note(Some("acme")).contains("ask an owner of acme on GitHub"));
        assert!(super::org_note(None).contains("ask one of its owners"));
    }
}
