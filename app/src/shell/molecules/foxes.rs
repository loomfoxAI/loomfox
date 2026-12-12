//! Foxes on projects: each fox gets its own hidden branch and folder per code project, made on
//! first use. "+ Add fox to project", the New fox dialog, and the fox header above the tabs.

use loomfox_core::platform::RealPath;
use std::collections::HashSet;
use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, FontWeight, Window, div, img, prelude::*, px};
use loomfox_core::fox::{self, GOD, NewFox};
use loomfox_core::WorktreeKind;

use crate::shell::Shell;
use crate::shell::templates::companies::Page;
use crate::tokens::brand;
use crate::data::{self, FoxView};
use crate::tokens::theme::Theme;
use crate::ui::input::TextInput;
use crate::ui::textarea::Textarea;

pub(in crate::shell) struct NewFoxForm {
    pub open: bool,
    pub name: Entity<TextInput>,
    pub role: Entity<TextInput>,
    pub model: Entity<TextInput>,
    pub memory: Entity<TextInput>,
    pub reports_to: String,
    pub reports_open: bool,
    /// The agent its tasks start with (an installed agent's id).
    pub agent: Option<String>,
    pub agent_open: bool,
    /// Names of the checked skills.
    pub skills: HashSet<String>,
    pub error: Option<String>,
    pub busy: bool,
    pub portrait: crate::shell::molecules::portraits::Picker,
}

impl NewFoxForm {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            open: false,
            name: cx.new(|cx| TextInput::new(cx).placeholder("Any name")),
            role: cx.new(|cx| TextInput::new(cx).placeholder("What it does, e.g. writer, QA, designer")),
            model: cx.new(|cx| TextInput::new(cx).placeholder("default")),
            memory: cx.new(|cx| Textarea::new(cx).placeholder("Something this agent should always remember.")),
            reports_to: GOD.into(),
            reports_open: false,
            agent: None,
            agent_open: false,
            skills: HashSet::new(),
            error: None,
            busy: false,
            portrait: crate::shell::molecules::portraits::Picker::new(None, None),
        }
    }
}

/// A fox's face: the portrait from `fox.toml` when there is one, else its initial in a rounded
/// square.
pub(in crate::shell) fn fox_avatar(name: &str, portrait: Option<&PathBuf>, size: f32) -> AnyElement {
    face(name, portrait, size, px((size / 4.0).max(3.0)))
}

/// A fox's face cropped to a circle, for small badges.
pub(in crate::shell) fn fox_badge(name: &str, portrait: Option<&PathBuf>, size: f32) -> AnyElement {
    face(name, portrait, size, px(size / 2.0))
}

fn face(name: &str, portrait: Option<&PathBuf>, size: f32, radius: gpui::Pixels) -> AnyElement {
    if let Some(portrait) = portrait {
        return img(portrait.clone()).flex_none().size(px(size)).rounded(radius).into_any_element();
    }
    let initial: String = name.chars().take(1).collect::<String>().to_uppercase();
    div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius)
        .bg(brand::fox_orange().opacity(0.16))
        .border_1()
        .border_color(brand::fox_orange().opacity(0.35))
        .text_color(brand::apricot())
        .text_size(px(size * 0.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initial)
        .into_any_element()
}

/// You (GOD): the picture in the app's folder (`avatar.png`, `.jpg` or `.webp`), else the
/// starburst in the active globe's hue. Never a letter, which could be a worker's.
pub(in crate::shell) fn you_avatar(size: f32, _theme: &Theme) -> AnyElement {
    if let Some(picture) = you_picture() {
        return img(picture).flex_none().size(px(size)).rounded(px(size * 0.1875)).into_any_element();
    }
    crate::shell::atoms::starburst::starburst(crate::data::active_hue(), size)
}

/// The picture formats `avatar.{ext}` may have.
const PICTURE_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

thread_local! {
    /// The user's picture, looked up once and again after [`set_you_picture`].
    static PICTURE: std::cell::RefCell<Option<Option<PathBuf>>> = const { std::cell::RefCell::new(None) };
}

/// The user's own picture in the app's folder, if they added one.
pub(in crate::shell) fn you_picture() -> Option<PathBuf> {
    PICTURE.with(|picture| {
        picture
            .borrow_mut()
            .get_or_insert_with(|| {
                let dir = crate::ui_state::state_dir()?;
                PICTURE_EXTS.iter().map(|ext| dir.join(format!("avatar.{ext}"))).find(|path| path.is_file())
            })
            .clone()
    })
}

/// Keeps `file` (a PNG, JPEG or WebP of up to 5 MB) as the user's picture: `avatar.{ext}` in the
/// app's folder, replacing one of another format.
pub(in crate::shell) fn set_you_picture(file: &std::path::Path) -> Result<(), String> {
    let portrait = fox::Portrait::from_file(file)?;
    let dir = crate::ui_state::state_dir().ok_or("No folder for Loomfox's settings.")?;
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for ext in PICTURE_EXTS {
        let _ = std::fs::remove_file(dir.join(format!("avatar.{ext}")));
    }
    let path = dir.join(format!("avatar.{}", portrait.ext));
    loomfox_core::write_atomic(&path, &portrait.bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    PICTURE.with(|picture| *picture.borrow_mut() = None);
    Ok(())
}

/// Names a new worker starts with, so hiring never waits on naming: short and neutral.
const SUGGESTED_NAMES: [&str; 12] =
    ["Reed", "Riley", "Sage", "Quinn", "Avery", "Rowan", "Emery", "Parker", "Reese", "Jordan", "Casey", "Skyler"];

/// The first suggested name no bot in the company has yet; past the list, "Bot N".
pub(in crate::shell) fn suggested_name(taken: &[String]) -> String {
    let free = |name: &str| !taken.iter().any(|other| other.trim().eq_ignore_ascii_case(name));
    SUGGESTED_NAMES
        .iter()
        .find(|name| free(name))
        .map(|name| name.to_string())
        .unwrap_or_else(|| (2..).map(|n| format!("Bot {n}")).find(|name| free(name)).unwrap_or_default())
}

pub(in crate::shell) fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

// Rows and Run as.
impl Shell {
    /// The row whose folder is `folder` (compared canonically), as the sidebar has it.
    pub(in crate::shell) fn row_path(&self, folder: &std::path::Path) -> Option<PathBuf> {
        let folder = folder.real_path().unwrap_or_else(|_| folder.to_path_buf());
        self.rows()
            .iter()
            .find(|row| row.path.real_path().is_ok_and(|path| path == folder))
            .map(|row| row.path.clone())
    }

    /// Where Run as runs on project `project`: the selected row when it is in that project and
    /// has a folder, else the repo. The fox only names who the session runs as; no folder is
    /// made for it (tasks have their own).
    pub(in crate::shell) fn run_as(
        &mut self,
        project: usize,
        fox: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, Option<String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let selected =
            self.selected_row().filter(|row| row.project == project && row.exists).map(|row| row.path.clone());
        let repo = self
            .rows()
            .iter()
            .find(|row| row.project == project && row.kind == WorktreeKind::Main)
            .map(|row| row.path.clone());
        if let Some(folder) = selected.or(repo) {
            then(self, folder, fox, window, cx);
        }
    }
}

// New fox.
impl Shell {
    /// Hire a worker: Settings › Hire a worker, reporting to you.
    pub(in crate::shell) fn open_new_fox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_hire(None, window, cx);
    }

    /// Hire worker's form, ready to go: a suggested name, the role Assistant, reporting to the
    /// user, the recommended agent and a fresh portrait.
    pub(in crate::shell) fn reset_new_fox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = &mut self.new_fox;
        form.error = None;
        form.busy = false;
        form.reports_to = GOD.into();
        form.skills.clear();
        form.agent_open = false;
        // The default installed agent (the last started, else the recommended one).
        self.new_fox.agent = self.agents.default_agent().map(|spec| spec.id);
        self.new_fox.portrait = crate::shell::molecules::portraits::Picker::new(self.current_company(), None);
        let taken: Vec<String> =
            self.current_company().map(|company| company.profiles.iter().map(|fox| fox.name.clone()).collect()).unwrap_or_default();
        let form = &mut self.new_fox;
        for input in [&form.model, &form.memory] {
            input.update(cx, |input, cx| input.set_text("", window, cx));
        }
        form.name.update(cx, |input, cx| input.set_text(suggested_name(&taken), window, cx));
        form.role.update(cx, |input, cx| input.set_text("Assistant", window, cx));
    }

    pub(in crate::shell) fn create_new_fox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let form = &self.new_fox;
        let names: Vec<String> = company.profiles.iter().map(|profile| profile.name.clone()).collect();
        let name = match fox::validate_display_name(&form.name.read(cx).text(), &names) {
            Ok(name) => name,
            Err(error) => {
                self.new_fox.error = Some(error);
                cx.notify();
                return;
            },
        };
        let id = company.new_fox_id(&name);
        let mut new = NewFox {
            id: id.clone(),
            name,
            role: form.role.read(cx).text().trim().to_string(),
            reports_to: form.reports_to.clone(),
            model: form.model.read(cx).text().trim().to_string(),
            agent: form.agent.clone().unwrap_or_default(),
            skills: company.skills.iter().filter(|skill| form.skills.contains(&skill.name)).cloned().collect(),
            memory: form.memory.read(cx).text().to_string(),
            portrait: form.portrait.portrait(),
            ..NewFox::default()
        };
        let company_path = company.path.clone();
        // The Hire page's sections: checked before anything is written.
        let add = match self.hire_extras(&mut new, cx) {
            Ok(add) => add,
            Err(error) => {
                self.new_fox.error = Some(error);
                cx.notify();
                return;
            },
        };
        let root = self.root.clone();
        self.new_fox.busy = true;
        self.new_fox.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            // Connectors picked from the list join the company with the worker.
            for id in &add {
                let entry = loomfox_core::worker::entry(id).ok_or_else(|| format!("{id} isn't in the connectors list."))?;
                loomfox_core::worker::add_connector(&company_path, loomfox_core::worker::Connector::from_entry(entry, false))?;
            }
            fox::create_fox(&company_path, &new)?;
            // Your OK at hire: its agent's trust for every channel folder there is now.
            if new.trust_folders
                && let Some(claude_json) = loomfox_core::folder_trust::user_claude_json()
            {
                // The bot is hired either way, and its grant is kept: the key is written again
                // before its first wake.
                if let Err(error) = loomfox_core::folder_trust::grant(&company_path, &new.id, &claude_json) {
                    eprintln!("loomfox: {error}");
                }
            }
            let companies = data::load(root);
            let git = data::statuses(&companies);
            Ok::<_, String>((companies, git))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.new_fox.busy = false;
                match result {
                    Ok((companies, git)) => {
                        this.close_settings(cx);
                        this.apply(companies, git, cx);
                        cx.notify();
                    },
                    Err(error) => {
                        this.new_fox.error = Some(error);
                        cx.notify();
                    },
                }
            });
        })
        .detach();
    }
}

/// What a click on bot `id`'s face or name opens: its page, in Companies only (only the top
/// nav changes mode). Not you, nor a bot the company no longer has.
pub(in crate::shell) fn bot_target(mode: usize, company: &data::CompanyView, id: &str) -> Option<Page> {
    (mode == crate::shell::COMPANIES_MODE && id != GOD && company.profile(id).is_some()).then(|| Page::Worker(id.to_string()))
}

/// How a bot link shows it can be clicked: a face brightens, a name underlines.
#[derive(Clone, Copy)]
pub(in crate::shell) enum LinkLook {
    Face,
    Name,
}

// Bot links.
impl Shell {
    /// `element`, a bot's face or name, as a link to bot `id`'s page (see [`bot_target`]): a
    /// pointer, a hover look, and a click that goes no further, so the row it sits in keeps its
    /// own click. Anything else (you, a bot gone, Code mode) is `element` as it was.
    pub(in crate::shell) fn bot_link(
        &self,
        key: impl Into<String>,
        id: &str,
        look: LinkLook,
        element: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(page) = self.current_company().and_then(|company| bot_target(self.mode, company, id)) else {
            return element.into_any_element();
        };
        let key = key.into();
        let group = gpui::SharedString::from(format!("{key}-link"));
        crate::shell::pages::onboarding::probed(
            key.clone(),
            div()
                .id(gpui::SharedString::from(key))
                .group(group.clone())
                .flex_none()
                .min_w_0()
                .cursor_pointer()
                .map(|this| match look {
                    // A ring just outside the face, so nothing around it moves.
                    LinkLook::Face => this.relative().child(
                        div()
                            .absolute()
                            .top(px(-3.0))
                            .left(px(-3.0))
                            .right(px(-3.0))
                            .bottom(px(-3.0))
                            .rounded_lg()
                            .border_2()
                            .border_color(brand::fox_orange().opacity(0.7))
                            .invisible()
                            .group_hover(group.clone(), |this| this.visible()),
                    ),
                    LinkLook::Name => this.hover(|style| style.underline()),
                })
                .child(element)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.co.worker_tab = crate::shell::pages::bot_page::BotTab::default();
                    this.go(page.clone(), cx);
                })),
        )
    }
}

/// The display name of fox `id`, from its profile when loaded.
pub(in crate::shell) fn display(profile: Option<&FoxView>, id: &str) -> String {
    profile.map(|profile| profile.name.clone()).unwrap_or_else(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::{Page, bot_target, suggested_name};

    /// A bot's face or name links to its page in Companies; you, a bot gone and Code mode
    /// don't link (only the top nav changes mode).
    #[test]
    fn a_bot_link_opens_its_page_in_companies_only() {
        let company = crate::data::CompanyView {
            profiles: vec![crate::data::FoxView { id: "wren".into(), name: "Wren".into(), ..Default::default() }],
            ..Default::default()
        };
        assert_eq!(bot_target(crate::shell::COMPANIES_MODE, &company, "wren"), Some(Page::Worker("wren".into())));
        assert_eq!(bot_target(crate::shell::COMPANIES_MODE, &company, loomfox_core::fox::GOD), None, "you have no bot page");
        assert_eq!(bot_target(crate::shell::COMPANIES_MODE, &company, "gone"), None, "a bot the company no longer has");
        assert_eq!(bot_target(crate::shell::COMPANIES_MODE, &company, ""), None);
        assert_eq!(bot_target(crate::shell::CODE_MODE, &company, "wren"), None, "Code mode stays in Code");
    }

    #[test]
    fn a_new_worker_starts_with_a_free_neutral_name() {
        assert_eq!(suggested_name(&[]), "Reed");
        assert_eq!(suggested_name(&["reed".into(), "Riley".into()]), "Sage");
        let all: Vec<String> = super::SUGGESTED_NAMES.iter().map(|name| name.to_string()).collect();
        assert_eq!(suggested_name(&all), "Bot 2");
    }
}
