//! Clone from GitHub (Add project's first item): the account to list, a search over its
//! repositories (or a pasted URL), the group the project joins, where it goes and its branch.
//! The lists come from `gh` (`loomfox_core::github`), read off the UI thread. Cloning itself is
//! the New project dialog's clone, and its progress shows in the left panel where the project
//! will land.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, Focusable, FontWeight, SharedString, Window, div, prelude::*, px, rgb};
use loomfox_core::github::{self, Access, Repo};

use crate::shell::Shell;
use crate::shell::organisms::tasks::SourceChoice;
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, GITHUB, GLOBE, LOCK, SEARCH, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::{Align, Side};

/// How many matches the list shows.
const SHOWN: usize = 5;

pub(in crate::shell) struct CloneUi {
    pub open: bool,
    pub query: Entity<TextInput>,
    /// Who `gh` is signed in as, once read.
    pub login: Option<String>,
    pub owners: Vec<String>,
    pub owner: Option<String>,
    pub owner_open: bool,
    pub repos: Vec<Repo>,
    /// `owner/name` of repositories the company has as projects already.
    pub have: BTreeSet<String>,
    pub loading: bool,
    /// The picked repository, by `owner/name`.
    pub picked: Option<String>,
    /// The group the project joins (None: no group).
    pub group: Option<usize>,
    pub error: Option<String>,
    /// Where GitHub stands (None until read): only Ready lists repositories.
    pub access: Option<Access>,
    /// The public URL field shown while GitHub isn't connected.
    pub url: Entity<TextInput>,
    /// Connect GitHub's sign-in, while it runs.
    pub signing_in: Option<crate::shell::organisms::github_connect::LoginRun>,
    /// Install with Homebrew, while it runs.
    pub installing: bool,
    /// A clone started here: its failure comes back to this dialog.
    pub cloning: Option<String>,
}

impl CloneUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            open: false,
            query: cx.new(|cx| TextInput::new(cx).bare().placeholder("Search repositories")),
            login: None,
            owners: Vec::new(),
            owner: None,
            owner_open: false,
            repos: Vec::new(),
            have: BTreeSet::new(),
            loading: false,
            picked: None,
            group: None,
            error: None,
            access: None,
            url: cx.new(|cx| TextInput::new(cx).bare().placeholder("https://github.com/owner/repo")),
            signing_in: None,
            installing: false,
            cloning: None,
        }
    }
}

/// A pasted clone URL rather than a search.
fn is_url(text: &str) -> bool {
    let text = text.trim();
    text.contains("://") || text.starts_with("git@")
}

impl Shell {
    /// Opens Clone from GitHub, joining group `group`, and reads the accounts and the first
    /// one's repositories.
    pub(crate) fn open_clone_github(&mut self, group: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let form = &mut self.projects.clone;
        form.open = true;
        form.picked = None;
        form.group = group;
        form.error = None;
        form.query.update(cx, |input, cx| input.set_text("", window, cx));
        let handle = form.query.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        let owner = form.owner.clone();
        self.load_clone_list(owner, cx);
    }

    /// Reads where GitHub stands and, once the globe uses gh's sign-in, the accounts,
    /// `owner`'s (else the first account's) repositories, and which of them are projects already.
    pub(in crate::shell) fn load_clone_list(&mut self, owner: Option<String>, cx: &mut Context<Self>) {
        let globe = self.clone_globe();
        let repos_here: Vec<PathBuf> =
            self.current_company().map(|company| company.projects.iter().filter_map(|p| p.repo.clone()).collect()).unwrap_or_default();
        self.projects.clone.loading = true;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let access = globe.as_deref().map(github::check).unwrap_or(Access::Missing);
            // Without the globe's consent nothing is listed.
            let Access::Ready(_) = &access else { return Ok((access, None)) };
            let login = github::signed_in()?;
            let owners = github::owners(&login);
            let origins: Vec<String> =
                repos_here.iter().filter_map(|repo| loomfox_core::git::origin_url(repo)).filter_map(|url| loomfox_core::pr::github_repo(&url)).collect();
            // The org picked: the one asked for, else the company's (where its projects come
            // from), else the first organization, else your own account.
            let linked = github::linked_org(&origins).and_then(|org| owners.iter().find(|owner| owner.eq_ignore_ascii_case(&org)).cloned());
            let owner = owner
                .filter(|owner| owners.contains(owner))
                .or(linked)
                .unwrap_or_else(|| owners[owners.len().min(2) - 1].clone());
            // Every account's lists, so org/repo can search them all.
            let mut repos = github::repos(&owner)?;
            for other in owners.iter().filter(|other| **other != owner) {
                repos.extend(github::repos(other).unwrap_or_default());
            }
            let have: BTreeSet<String> = origins.into_iter().collect();
            Ok::<_, String>((access, Some((login, owners, owner, repos, have))))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let form = &mut this.projects.clone;
                form.loading = false;
                match result {
                    Ok((access, None)) => {
                        form.access = Some(access);
                        form.login = None;
                        form.repos.clear();
                    },
                    Ok((access, Some((login, owners, owner, repos, have)))) => {
                        form.access = Some(access);
                        form.login = Some(login);
                        form.owners = owners;
                        form.owner = Some(owner.clone());
                        form.picked = repos
                            .iter()
                            .find(|repo| repo.owner() == owner && !have.contains(&repo.full_name))
                            .map(|repo| repo.full_name.clone());
                        form.repos = repos;
                        form.have = have;
                        form.error = None;
                    },
                    Err(error) => form.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Clone: the New project dialog's clone of the picked repository (or the pasted URL),
    /// into the picked group.
    fn clone_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.projects.clone.query.read(cx).text().trim().to_string();
        let url = if is_url(&query) {
            Some(query)
        } else {
            let form = &self.projects.clone;
            form.picked.as_ref().and_then(|picked| form.repos.iter().find(|repo| &repo.full_name == picked)).map(|repo| repo.url.clone())
        };
        let Some(url) = url else {
            self.projects.clone.error = Some("Pick a repository, or paste its URL.".into());
            cx.notify();
            return;
        };
        self.clone_url(url, window, cx);
    }

    /// Clones `url` with git into the picked group (a public URL needs no GitHub account).
    pub(in crate::shell) fn clone_url(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        if !is_url(&url) {
            self.projects.clone.error = Some("Paste the repository's URL, like https://github.com/owner/repo.".into());
            cx.notify();
            return;
        }
        self.projects.clone.cloning = Some(url.clone());
        self.projects.add_to_group = self.projects.clone.group;
        self.projects.clone.open = false;
        self.cancel_login(cx);
        self.open_clone_project(window, cx);
        let form = &mut self.tasks.new_project;
        form.open = false;
        form.source = SourceChoice::Clone;
        form.url.update(cx, |input, cx| input.set_text(url, window, cx));
        self.create_project(window, cx);
    }

    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    /// A clone on its way into group `group`, at git's progress `line`, as the left panel shows
    /// it (the checks can't hold a real clone mid-way).
    pub(crate) fn show_cloning(&mut self, url: &str, line: &str, group: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.projects.add_to_group = group;
        let form = &mut self.tasks.new_project;
        form.source = SourceChoice::Clone;
        form.busy = true;
        form.progress = Some(line.to_string());
        form.url.update(cx, |input, cx| input.set_text(url, window, cx));
        cx.notify();
    }

    pub(in crate::shell) fn clone_github_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.projects.clone;
        let Some(company) = self.current_company() else { return div().into_any_element() };
        if let Some(access) = form.access.as_ref().filter(|access| !matches!(access, Access::Ready(_))) {
            return self.connect_dialog(access, theme, cx);
        }
        let query = form.query.read(cx).text().to_string();
        let url = is_url(&query);
        // org/repo searches every account; a word, the picked org. Those already projects here
        // go after the rest.
        let everywhere = !url && query.contains('/');
        let owner_now = form.owner.clone().unwrap_or_default();
        let (first, elsewhere): (Vec<&Repo>, Vec<&Repo>) = if url {
            (Vec::new(), Vec::new())
        } else {
            let mut found = github::search(&form.repos, &owner_now, &query);
            found.first.sort_by_key(|repo| form.have.contains(&repo.full_name));
            found.elsewhere.sort_by_key(|repo| form.have.contains(&repo.full_name));
            let first: Vec<&Repo> = found.first.into_iter().take(SHOWN).collect();
            let room = SHOWN.saturating_sub(first.len()).max(2);
            (first, found.elsewhere.into_iter().take(room).collect())
        };
        let shown_count = first.len() + elsewhere.len();
        let picked = (!url).then(|| form.picked.clone()).flatten();
        let picked_repo = picked.as_ref().and_then(|picked| form.repos.iter().find(|repo| &repo.full_name == picked));

        // The account whose repositories are listed.
        let owner_label = if everywhere { "All my orgs".to_string() } else { form.owner.clone().unwrap_or_else(|| "GitHub".into()) };
        let mut owners = DropdownMenu::new("clone-owner", form.owner_open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(220.0))
            .trigger(
                div()
                    .id("clone-owner-trigger")
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .h(px(32.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if everywhere { icon(GITHUB).size(px(15.0)).text_color(theme.foreground).into_any_element() } else { crate::shell::molecules::project_tile::tile(&owner_label, None, 18.0).into_any_element() })
                    .child(owner_label)
                    .child(icon(CHEVRON_DOWN).size(px(13.0)).text_color(theme.muted_foreground)),
            )
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.projects.clone.owner_open = *open;
                cx.notify();
            }));
        for owner in &form.owners {
            let pick = owner.clone();
            owners = owners.item(MenuItem::new(owner.clone()).checked(form.owner.as_deref() == Some(owner.as_str())).on_select(
                cx.listener(move |this, _, _, cx| {
                    let form = &mut this.projects.clone;
                    form.owner_open = false;
                    form.picked = form
                        .repos
                        .iter()
                        .find(|repo| repo.owner() == pick && !form.have.contains(&repo.full_name))
                        .map(|repo| repo.full_name.clone());
                    form.owner = Some(pick.clone());
                    cx.notify();
                }),
            ));
        }
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(GITHUB).size(px(18.0)).text_color(theme.foreground))
                    .child(div().text_size(px(16.0)).font_weight(FontWeight::BOLD).child("Clone from GitHub")),
            )
            // Clear of the dialog's close button.
            .child(
                div()
                    .mr(px(28.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().text_sm().text_color(theme.muted_foreground).child("GitHub org"))
                    .child(owners),
            );

        let search = div()
            .h(px(42.0))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(brand::fox_orange().opacity(0.7))
            .bg(theme.background)
            .child(icon(SEARCH).size(px(14.0)).text_color(theme.muted_foreground))
            .child(crate::shell::templates::companies::probed_wide("clone-search", div().w_full().min_w_0().child(form.query.clone())))
            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(if everywhere {
                format!("Searching your orgs: {}", form.owners.join(", "))
            } else {
                "type org/repo to search every org you can access".to_string()
            }));

        let now = crate::activity::now();
        let list: AnyElement = if form.loading && form.repos.is_empty() {
            div().py_3().text_sm().text_color(theme.muted_foreground).child("Reading your repositories…").into_any_element()
        } else if url {
            div().py_3().text_sm().text_color(theme.muted_foreground).child("Clone clones this URL.").into_any_element()
        } else if shown_count == 0 && form.error.is_none() {
            div().py_3().text_sm().text_color(theme.muted_foreground).child("No repository by that name.").into_any_element()
        } else {
            let row = |(n, repo): (usize, &Repo)| {
                    let on = picked.as_deref() == Some(repo.full_name.as_str());
                    let have = form.have.contains(&repo.full_name);
                    let name = repo.full_name.clone();
                    let age = loomfox_core::time::parse_rfc3339(&repo.updated)
                        .map(|at| format!("{} ago", crate::activity::ago(at as i64, now)))
                        .unwrap_or_default();
                    crate::shell::pages::onboarding::probed(
                        format!("clone-repo-{n}"),
                        div()
                            .id(("clone-repo", n))
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .px(px(14.0))
                            .py(px(9.0))
                            .rounded(px(9.0))
                            .border_1()
                            .cursor_pointer()
                            .border_color(if on { brand::fox_orange().opacity(0.55) } else { gpui::transparent_black() })
                            .when(on, |this| this.bg(rgb(0x1f1610)))
                            .hover(|style| style.bg(brand::panel_raised()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.projects.clone.picked = Some(name.clone());
                                cx.notify();
                            }))
                            .child(icon(if repo.private { LOCK } else { GLOBE }).size(px(13.0)).text_color(theme.muted_foreground))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_sm()
                                            .child(gpui::StyledText::new(repo.full_name.clone()).with_highlights([
                                                (0..repo.owner_prefix().len(), gpui::HighlightStyle { color: Some(theme.muted_foreground), ..Default::default() }),
                                                (
                                                    repo.owner_prefix().len()..repo.full_name.len(),
                                                    gpui::HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() },
                                                ),
                                            ])),
                                    )
                                    .when(!repo.description.is_empty(), |this| {
                                        this.child(div().truncate().text_xs().text_color(theme.muted_foreground).child(repo.description.clone()))
                                    }),
                            )
                            .when(have, |this| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .px(px(7.0))
                                        .py(px(1.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(brand::fox_orange().opacity(0.55))
                                        .text_xs()
                                        .text_color(brand::apricot())
                                        .child("In Loomfox"),
                                )
                            })
                            .children(repo.language.clone().map(|language| {
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(div().size(px(7.0)).rounded_full().bg(brand::review()))
                                    .child(language)
                            }))
                            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(age)),
                    )
            };
            let split = first.len();
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(first.into_iter().enumerate().map(row))
                // The other orgs' matches, after a rule.
                .when(!elsewhere.is_empty() && split > 0, |this| this.child(div().my(px(6.0)).h(px(1.0)).bg(theme.border)))
                .children(elsewhere.into_iter().enumerate().map(|(n, repo)| (split + n, repo)).map(row))
                .when(everywhere, |this| {
                    this.child(
                        div()
                            .pt(px(8.0))
                            .flex()
                            .flex_wrap()
                            .gap_x(px(4.0))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Searches only orgs and accounts your GitHub sign-in can see. Missing an org?")
                            .child(crate::shell::pages::onboarding::probed(
                                "clone-grant",
                                div()
                                    .id("clone-grant")
                                    .cursor_pointer()
                                    .text_color(brand::fox_orange())
                                    .hover(|style| style.underline())
                                    .on_click(cx.listener(|this, _, _, cx| this.open_in_browser(github::GRANT_URL, cx)))
                                    .child("Grant Loomfox access on GitHub"),
                            )),
                    )
                })
                .into_any_element()
        };

        // The group it joins.
        let groups = self.company_ui().groups;
        let group_chip = |id: SharedString, on: bool, text: String| {
            div()
                .id(id)
                .px(px(10.0))
                .h(px(32.0))
                .flex()
                .items_center()
                .rounded(px(8.0))
                .border_1()
                .cursor_pointer()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .border_color(if on { brand::fox_orange() } else { theme.border })
                .when(on, |this| this.bg(brand::fox_orange().opacity(0.08)).text_color(brand::apricot()))
                .hover(|style| style.bg(brand::panel_raised()))
                .child(text)
        };
        let mut chips: Vec<AnyElement> = groups
            .iter()
            .enumerate()
            .map(|(ix, group)| {
                group_chip(SharedString::from(format!("clone-group-{ix}")), form.group == Some(ix), group.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.projects.clone.group = Some(ix);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        chips.push(
            group_chip("clone-group-none".into(), form.group.is_none(), "No group".into())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.projects.clone.group = None;
                    cx.notify();
                }))
                .into_any_element(),
        );

        // Where it goes, and its branch.
        let name = if url { crate::shell::organisms::tasks::repo_name(&query) } else { picked_repo.map(|repo| repo.name().to_string()) };
        let folder = name
            .as_deref()
            .map(|name| crate::shell::display_path(&company.path.join("projects").join(loomfox_core::fox::slug(name))))
            .unwrap_or_default();
        let branch = picked_repo.and_then(|repo| repo.default_branch.clone()).unwrap_or_else(|| "default branch".into());
        let field = |text: String, mono: bool| {
            div()
                .h(px(40.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .rounded(px(9.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .text_sm()
                .when(mono, |this| this.font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(12.5)))
                .child(div().min_w_0().truncate().child(text))
        };
        let label = |text: &'static str| div().text_sm().text_color(theme.muted_foreground).child(text);
        let lower = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .pt(px(16.0))
            .border_t_1()
            .border_color(theme.border)
            .child(div().flex().flex_col().gap(px(8.0)).child(label("Group")).child(div().flex().flex_wrap().gap(px(8.0)).children(chips)))
            .child(
                div()
                    .flex()
                    .gap(px(14.0))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(8.0)).child(label("Folder")).child(field(folder, false)))
                    .child(div().w(px(150.0)).flex_none().flex().flex_col().gap(px(8.0)).child(label("Branch")).child(field(branch, true))),
            )
            .when_some(form.error.clone(), |this, error| this.child(crate::shell::organisms::tasks::error_box(error, theme)));

        let signed = match &form.login {
            Some(login) => format!("Signed in to GitHub as {login}"),
            None => String::new(),
        };
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .child(div().mr_auto().text_sm().text_color(theme.muted_foreground).child(signed))
            .child(Button::new("clone-cancel", "Cancel").variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| {
                this.projects.clone.open = false;
                this.cancel_login(cx);
            })))
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("clone-footer-", &bounds))
            .child({
                let this = cx.entity().downgrade();
                crate::shell::pages::onboarding::pill_button("clone-go", "Clone".to_string(), false, move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.clone_picked(window, cx));
                })
            });
        Dialog::new("clone-github", form.open)
            .width(px(640.0))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.projects.clone.open = false;
                    this.cancel_login(cx);
                }
            }))
            .child(div().flex().flex_col().gap(px(14.0)).child(head).child(search).child(list).child(lower))
            .footer(footer)
            .into_any_element()
    }
}

impl Shell {
    /// Clone from GitHub while GitHub isn't connected: "Not connected", the Connect panel, a
    /// public URL, and Cancel (which also stops a sign-in).
    fn connect_dialog(&self, access: &Access, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(GITHUB).size(px(18.0)).text_color(theme.foreground))
                    .child(div().text_size(px(16.0)).font_weight(FontWeight::BOLD).child("Clone from GitHub")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    // Clear of the dialog's close button.
                    .mr(px(28.0))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(div().size(px(7.0)).rounded_full().bg(theme.muted_foreground))
                    .child("Not connected"),
            );
        let footer = div()
            .w_full()
            .flex()
            .justify_end()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("clone-footer-", &bounds))
            .child(Button::new("clone-cancel", "Cancel").variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| {
                this.projects.clone.open = false;
                this.cancel_login(cx);
            })));
        Dialog::new("clone-github", self.projects.clone.open)
            .width(px(640.0))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.projects.clone.open = false;
                    this.cancel_login(cx);
                }
            }))
            .child(div().flex().flex_col().gap(px(16.0)).child(head).child(self.connect_body(access, theme, cx)))
            .footer(footer)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::is_url;

    #[test]
    fn a_url_is_cloned_as_pasted_and_a_word_is_a_search() {
        assert!(is_url("https://github.com/kitsune-studio/booking-widget"));
        assert!(is_url("git@github.com:kitsune-studio/booking-widget.git"));
        assert!(!is_url("book"));
        assert!(!is_url(""));
    }
}
