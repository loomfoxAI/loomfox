//! New globe: a full-window page in three steps (its name and light, what goes inside, and what
//! first), with what it will look like in the switcher and on disk beside it. Creating it switches
//! the window to it; the globe left keeps running.

use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, FontWeight, KeyDownEvent, Subscription, Window, div, prelude::*, px};
use loomfox_core::globe_new::{self, Contents, HUES, NewGlobe};

use crate::app_menu;
use crate::shell::atoms::starburst::starburst;
use crate::shell::pages::onboarding::{headline, pill_button, probed, small_label};
use crate::shell::Shell;
use crate::tokens::brand;
use crate::tokens::icons::{ARROW_LEFT, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::input::{InputEvent, TextInput};

const STEPS: [&str; 3] = ["Name", "Contents", "Ready"];
const LEFT_W: f32 = 460.0;
const PREVIEW_W: f32 = 420.0;

/// What goes inside, in the order the Contents step lists them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum Fill {
    #[default]
    Nothing,
    Copy,
    Folder,
}

pub(in crate::shell) struct NewGlobeUi {
    pub step: usize,
    pub name: Entity<TextInput>,
    pub hue: u16,
    pub fill: Fill,
    /// The folder "An existing globe folder…" picked.
    pub folder: Option<PathBuf>,
    pub error: Option<String>,
    /// The folder names under `globes/` when the page opened, for the slug it shows.
    pub taken: Vec<String>,
    /// The globe that was active when the page opened: (its name, its switcher index).
    pub previous: Option<(String, usize)>,
    /// The globe made, once Create globe worked: its name.
    pub made: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub(in crate::shell) fn open_new_globe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.globe_menu.open = false;
        self.reload_globes();
        let name = cx.new(|cx| TextInput::new(cx).placeholder("Client work"));
        let typed = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submit(_) => this.new_globe_continue(window, cx),
            InputEvent::Change(_) => {
                if let Some(new) = this.new_globe.as_mut() {
                    new.error = None;
                }
                cx.notify();
            },
        });
        let focus = gpui::Focusable::focus_handle(name.read(cx), cx);
        window.focus(&focus, cx);
        let taken = self.root.as_deref().map(globe_new::taken).unwrap_or_default();
        let previous = self.active_globe_ix().map(|ix| (self.globes[ix].name.clone(), ix));
        self.new_globe = Some(NewGlobeUi {
            step: 0,
            name,
            hue: HUES[0],
            fill: Fill::Nothing,
            folder: None,
            error: None,
            taken,
            previous,
            made: None,
            _subscriptions: vec![typed],
        });
        cx.notify();
    }

    /// Opens the page with `name` typed, for the screenshot checks.
    #[cfg(feature = "screenshot")]
    pub fn show_new_globe(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_globe(window, cx);
        if let Some(new) = self.new_globe.as_ref() {
            new.name.update(cx, |input, cx| input.prefill(name.to_string(), cx));
        }
    }

    fn close_new_globe(&mut self, cx: &mut Context<Self>) {
        self.new_globe = None;
        self.refocus = true;
        cx.notify();
    }

    fn new_globe_name(&self, cx: &gpui::App) -> String {
        self.new_globe.as_ref().map(|new| new.name.read(cx).text().trim().to_string()).unwrap_or_default()
    }

    fn new_globe_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_globe_name(cx);
        let Some(new) = self.new_globe.as_mut() else { return };
        match new.step {
            0 if name.is_empty() => new.error = Some("Give the globe a name.".into()),
            0 => {
                new.error = None;
                new.step = 1;
            },
            1 => self.create_new_globe(window, cx),
            _ => {},
        }
        cx.notify();
    }

    fn create_new_globe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_globe_name(cx);
        let active = self.active_globe().map(|globe| globe.path.clone());
        let Some(new) = self.new_globe.as_mut() else { return };
        let contents = match new.fill {
            Fill::Nothing => Ok(Contents::Empty),
            Fill::Copy => active.map(Contents::CopyFrom).ok_or_else(|| "There is no globe to copy from yet.".to_string()),
            Fill::Folder => new.folder.clone().map(Contents::Folder).ok_or_else(|| "Pick the globe folder first.".to_string()),
        };
        let root = self.root.clone();
        let made = contents.and_then(|contents| {
            let root = root.ok_or("No home folder for Loomfox.")?;
            std::fs::create_dir_all(&root).map_err(|error| format!("{}: {error}", root.display()))?;
            globe_new::create(&root, &NewGlobe { name: name.clone(), hue: new.hue, contents })
        });
        match made {
            Ok(made) => {
                // The wizard goes on only once the new globe is the one shown.
                let switched = self.switch_globe(&made.globe.account, window, cx);
                let Some(new) = self.new_globe.as_mut() else { return };
                if !switched {
                    new.error = Some(t!("main.globe_not_opened").into_owned());
                    cx.notify();
                    return;
                }
                new.step = 2;
                new.error = match made.skipped.as_slice() {
                    [] => None,
                    skipped => Some(format!(
                        "Left behind (linked from outside your globe and the skill library): {}.",
                        skipped.join(", ")
                    )),
                };
                new.made = Some(made.globe.name());
            },
            Err(error) => new.error = Some(error),
        }
        cx.notify();
    }

    fn pick_globe_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Use this globe".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                if let Some(new) = this.new_globe.as_mut() {
                    new.folder = Some(path);
                    new.fill = Fill::Folder;
                    new.error = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ready › Open a code project: a company is made first (named for the globe) when the globe
    /// has none, since projects live in a company. The project is added where you are.
    pub(in crate::shell) fn new_globe_open_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .new_globe
            .as_ref()
            .and_then(|new| new.made.clone())
            .or_else(|| self.active_globe().map(|globe| globe.name.clone()))
            .unwrap_or_else(|| "My company".into());
        self.close_new_globe(cx);
        if self.companies.is_empty() {
            match self.make_company(&name) {
                Ok(path) => {
                    // The project goes in that company: picked once it is read.
                    self.reload_then(cx, move |this, window, cx| {
                        // Only into the company just made, never some other one.
                        let Some(ix) = this.companies.iter().position(|company| company.path == path) else { return };
                        this.select_company(ix, window, cx);
                        if this.current_company().map(|company| &company.path) != Some(&path) {
                            return;
                        }
                        this.add_project_here(window, cx);
                    });
                    return;
                },
                Err(error) => {
                    eprintln!("loomfox: {error}");
                    return;
                },
            }
        }
        self.add_project_here(window, cx);
    }

    /// The folder picked becomes a project in the mode you are in, as File › Add Folder… does:
    /// Companies links it to the company (it shows in its projects), Code adds and selects it.
    /// The mode stays; only the top nav changes it.
    fn add_project_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == crate::shell::CODE_MODE {
            self.browse_for_project(window, cx);
        } else {
            self.open_folder_here(window, cx);
        }
    }

    /// A globe switched to, while its companies are read: its light and name, and shapes where
    /// its companies come.
    pub(in crate::shell) fn globe_opening(&self, name: &str, hue: u16, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        probed(
            "globe-opening",
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_4()
                .bg(theme.background)
                .child(starburst(hue, 56.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_color(theme.muted_foreground)
                        .child(crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 14.0, "globe-opening", theme, cx))
                        .child(t!("main.opening_globe", name = name).into_owned()),
                )
                .child(div().w(px(320.0)).child(crate::shell::atoms::waiting::placeholder("globe-opening", &[(1.0, 14.0), (0.8, 14.0), (0.6, 14.0)], 10.0, cx))),
        )
    }

    /// What an empty globe shows beside the rail: its light, and the two ways to start.
    pub(in crate::shell) fn empty_globe(&self, name: &str, hue: u16, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(theme.background)
            .child(starburst(hue, 88.0))
            .child(div().mt_6().text_size(px(28.0)).font_weight(FontWeight::SEMIBOLD).child(format!("{name} is empty")))
            .child(
                div()
                    .mt_3()
                    .max_w(px(460.0))
                    .text_center()
                    .text_color(theme.muted_foreground)
                    .child("A new globe starts with nothing from your other globes: no companies, bots, skills or memories."),
            )
            .child(
                div()
                    .mt_6()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(probed(
                        "empty-start-company",
                        pill_button(
                            "empty-start-company",
                            "Start a company".into(),
                            false,
                            |_, window, cx| window.dispatch_action(Box::new(app_menu::NewCompany), cx),
                        ),
                    ))
                    .child(probed(
                        "empty-open-project",
                        Button::new("empty-open-project", "Open a code project")
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(|this, _, window, cx| this.new_globe_open_project(window, cx))),
                    )),
            )
            .into_any_element()
    }

    fn new_globe_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        match keys.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                self.close_new_globe(cx);
            },
            "enter" if keys.modifiers.platform => {
                cx.stop_propagation();
                self.new_globe_continue(window, cx);
            },
            _ => {},
        }
    }

    pub(in crate::shell) fn new_globe_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(new) = self.new_globe.as_ref() else { return div().into_any_element() };
        let body = match new.step {
            0 => self.new_globe_name_step(new, theme, cx),
            1 => self.new_globe_contents_step(new, theme, cx),
            _ => self.new_globe_ready_step(new, theme, cx),
        };
        let marks = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().flex().items_center().gap(px(6.0)).children((0..STEPS.len()).map(|ix| {
                let color = match ix.cmp(&new.step) {
                    std::cmp::Ordering::Less => brand::fox_orange().opacity(0.4),
                    std::cmp::Ordering::Equal => brand::fox_orange(),
                    std::cmp::Ordering::Greater => theme.border,
                };
                div().h(px(4.0)).w(px(if ix == new.step { 28.0 } else { 12.0 })).rounded_full().bg(color)
            })))
            .child(div().text_xs().text_color(theme.muted_foreground).child(format!("Step {} of {} · {}", new.step + 1, STEPS.len(), STEPS[new.step])));
        let error = new.error.clone().map(|text| div().text_sm().text_color(theme.destructive).child(text));
        let left = div()
            .w(px(LEFT_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap_6()
            .child(marks)
            .child(body)
            .children(error)
            .child(self.new_globe_nav(new, theme, cx));
        let bar = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(52.0))
            .px_6()
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_size(px(18.0)).font_weight(FontWeight::BOLD).child("loomfox"))
            .when(new.step < 2, |this| {
                this.child(probed(
                    "ng-cancel",
                    Button::new("ng-cancel", "Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| this.close_new_globe(cx))),
                ))
            });
        div()
            .id("new-globe")
            .on_key_down(cx.listener(Self::new_globe_key))
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.background)
            .child(
                div()
                    .pt(px(52.0))
                    .flex()
                    .items_center()
                    .gap(px(64.0))
                    .child(left)
                    .child(self.new_globe_preview(new, theme, cx)),
            )
            .child(bar)
            .into_any_element()
    }

    fn new_globe_name_step(&self, new: &NewGlobeUi, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let swatches = HUES.into_iter().enumerate().map(|(ix, hue)| {
            let on = new.hue == hue;
            div()
                .id(("ng-hue", ix))
                .flex_none()
                .p(px(2.0))
                .rounded(px(10.0))
                .border_2()
                .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                .hover(|style| style.border_color(if on { brand::fox_orange() } else { theme.border }))
                .cursor_pointer()
                .child(starburst(hue, 36.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(new) = this.new_globe.as_mut() {
                        new.hue = hue;
                    }
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(headline("A new world,", "yours to run."))
            .child(div().text_color(theme.muted_foreground).child(
                "A globe keeps its own companies, bots, memories and sign-ins, apart from your other globes. \
                 Good for a client, a side project, or a team you run separately.",
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(small_label("Name", theme))
                    .child(probed("ng-name", new.name.clone())),
            )
            .child(
                div().flex().flex_col().gap_2().child(small_label("Its light", theme)).child(
                    div()
                        .flex()
                        .gap_1()
                        .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ng-hue-", &bounds))
                        .children(swatches),
                ),
            )
            .into_any_element()
    }

    fn new_globe_contents_step(&self, new: &NewGlobeUi, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let from = self.active_globe().map(|globe| globe.name.clone()).unwrap_or_else(|| "your globe".into());
        let folder_line = match &new.folder {
            Some(folder) => crate::shell::display_path(folder),
            None => "One you moved from another Mac, or keep in a synced folder. Opens a folder picker.".into(),
        };
        let choices = [
            (Fill::Nothing, "Nothing yet".to_string(), "An empty globe. Loomfox walks you through your first company or project.".to_string()),
            (
                Fill::Copy,
                format!("Skills and bots from {from}"),
                "Copies your globe-level skills and bot profiles. Companies, memories and sign-ins stay behind.".into(),
            ),
            (Fill::Folder, "An existing globe folder…".into(), folder_line),
        ];
        let cards = choices.into_iter().enumerate().map(|(ix, (fill, title, line))| {
            let on = new.fill == fill;
            div()
                .id(("ng-contents", ix))
                .px_4()
                .py_3()
                .flex()
                .items_start()
                .gap_3()
                .rounded(px(10.0))
                .border_1()
                .border_color(if on { brand::fox_orange() } else { theme.border })
                .bg(if on { brand::panel_raised() } else { gpui::transparent_black() })
                .cursor_pointer()
                .hover(|style| style.border_color(if on { brand::fox_orange() } else { theme.muted_foreground }))
                .child(
                    div()
                        .flex_none()
                        .mt(px(3.0))
                        .size(px(14.0))
                        .rounded_full()
                        .border_2()
                        .border_color(if on { brand::fox_orange() } else { theme.muted_foreground })
                        .when(on, |this| this.child(div().m(px(2.0)).size(px(6.0)).rounded_full().bg(brand::fox_orange()))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(line)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if fill == Fill::Folder {
                        this.pick_globe_folder(cx);
                    }
                    if let Some(new) = this.new_globe.as_mut() {
                        new.fill = fill;
                        new.error = None;
                    }
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(headline("What goes", "inside?"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ng-contents-", &bounds))
                    .children(cards),
            )
            .into_any_element()
    }

    fn new_globe_ready_step(&self, new: &NewGlobeUi, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = new.made.clone().unwrap_or_default();
        // The globe left keeps its place in the switcher's order, which is by folder name.
        let back = new.previous.as_ref().map(|(previous, _)| {
            let ix = self.globes.iter().position(|globe| &globe.name == previous);
            let keys = ix.and_then(app_menu::switch_globe_keys).map(app_menu::shortcut_text);
            let switch = keys.map(|keys| format!(" Switch back with {keys}.")).unwrap_or_default();
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(format!("{previous} keeps running in the background.{switch}"))
        });
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(headline(&name, "is ready."))
            .child(div().text_color(theme.muted_foreground).child("You’re in it now. What first?"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(probed(
                        "ng-start-company",
                        pill_button(
                            "ng-start-company",
                            "Start a company".into(),
                            false,
                            cx.listener(|this, _, window, cx| {
                                this.close_new_globe(cx);
                                this.open_new_company(window, cx);
                            }),
                        ),
                    ))
                    .child(probed(
                        "ng-open-project",
                        Button::new("ng-open-project", "Open a code project")
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(|this, _, window, cx| this.new_globe_open_project(window, cx))),
                    ))
                    .child(probed(
                        "ng-done",
                        Button::new("ng-done", "Later")
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.close_new_globe(cx))),
                    )),
            )
            .children(back)
            .into_any_element()
    }

    /// Back, then Continue or Create globe. Ready has its own buttons.
    fn new_globe_nav(&self, new: &NewGlobeUi, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if new.step >= 2 {
            return div().into_any_element();
        }
        let back = (new.step == 1).then(|| {
            probed(
                "ng-back",
                Button::new("ng-back", "Back")
                    .variant(ButtonVariant::Ghost)
                    .leading(icon(ARROW_LEFT).size(px(14.0)).text_color(theme.muted_foreground))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(new) = this.new_globe.as_mut() {
                            new.step = 0;
                            new.error = None;
                        }
                        cx.notify();
                    })),
            )
        });
        let (id, label) = if new.step == 0 { ("ng-continue", "Continue") } else { ("ng-create", "Create globe") };
        div()
            .pt_2()
            .flex()
            .items_center()
            .justify_between()
            .child(div().flex().children(back))
            .child(probed(
                id,
                pill_button(id, label.into(), true, cx.listener(|this, _, window, cx| this.new_globe_continue(window, cx))),
            ))
            .into_any_element()
    }

    /// The new globe as the switcher will show it, and its folder on disk.
    fn new_globe_preview(&self, new: &NewGlobeUi, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let typed = new.name.read(cx).text().trim().to_string();
        let name = new.made.clone().unwrap_or_else(|| if typed.is_empty() { "New globe".into() } else { typed.clone() });
        let slug = match self.active_globe().filter(|_| new.made.is_some()) {
            Some(globe) => globe.account.clone(),
            None => globe_new::slug(&typed, &new.taken),
        };
        // Globes are listed by folder name, so that is where the new one lands.
        let mut accounts: Vec<String> = new.taken.clone();
        if !accounts.contains(&slug) {
            accounts.push(slug.clone());
        }
        accounts.sort();
        let ix = accounts.iter().position(|account| account == &slug);
        let keys = ix.and_then(app_menu::switch_globe_keys).map(app_menu::shortcut_text);
        let row = div()
            .px_3()
            .py(px(8.0))
            .flex()
            .items_center()
            .gap_3()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(starburst(new.hue, 32.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(div().text_xs().text_color(theme.muted_foreground).child("Empty")),
            )
            .children(keys.map(|keys| div().text_xs().text_color(theme.muted_foreground).child(keys)));
        let mut folders = vec!["globe.toml", "companies/"];
        if new.fill == Fill::Copy
            && let Some(from) = self.active_globe()
        {
            folders.extend(["skills/", "foxes/"].into_iter().filter(|folder| from.path.join(folder).is_dir()));
        }
        let tree = div()
            .flex()
            .flex_col()
            .gap_1()
            .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
            .text_xs()
            .child(div().text_color(theme.foreground).child(format!("{}/", self.globe_folder_text(&slug))))
            .children(folders.into_iter().map(|folder| {
                div().pl_4().text_color(theme.muted_foreground).child(folder)
            }));
        div()
            .w(px(PREVIEW_W))
            .flex_none()
            .p_6()
            .flex()
            .flex_col()
            .gap_6()
            .rounded(px(12.0))
            .bg(brand::panel())
            .border_1()
            .border_color(theme.border)
            .child(div().flex().flex_col().gap_3().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("In your switcher")).child(row))
            .child(div().flex().flex_col().gap_3().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("On disk")).child(tree))
            .into_any_element()
    }
}
