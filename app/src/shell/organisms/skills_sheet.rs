//! Skills & memories: the sheet the fox header's "N skills · M memories" pill opens. It lists
//! what the fox sees at each level (its own, the company's, the globe's), and adds skills from
//! the skills.sh library (`~/.agents/skills`, shared with every agent), the company or the globe
//! (linked by default, or copied), written new, or installed from GitHub or a folder through the
//! skills CLI. Memories can be read and added.

use loomfox_core::platform::RealPath;
use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, FontWeight, PathPromptOptions, Window, div, prelude::*, px};
use loomfox_core::Level;
use loomfox_core::skills::{self, LevelSkill, Mode};

use crate::shell::Shell;
use crate::tokens::icons::{ARROW_LEFT, PLUS, icon};
use crate::tokens::theme::Theme;
use crate::ui::badge::{Badge, BadgeVariant};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::input::TextInput;
use crate::ui::label::Label;
use crate::ui::tabs::Tabs;
use crate::ui::textarea::Textarea;

/// A memory file: its name, path and first line of text.
type MemoryFile = (String, PathBuf, String);

/// What the sheet lists, read when it opens and after each change.
#[derive(Default)]
pub(in crate::shell) struct SheetData {
    /// Fox, company, globe: each level's folder and its skills.
    levels: Vec<(Level, PathBuf, Vec<LevelSkill>)>,
    /// The user's home folder; the library is its `.agents/skills/`.
    home: Option<PathBuf>,
    library: Vec<LevelSkill>,
    /// Where each library skill came from, from the skills.sh lock.
    sources: std::collections::BTreeMap<String, String>,
    /// Fox, company, globe: each level's memory files (name, path, first line).
    memories: Vec<(Level, Vec<MemoryFile>)>,
}

impl SheetData {
    fn dir(&self, level: Level) -> Option<&PathBuf> {
        self.levels.iter().find(|(l, _, _)| *l == level).map(|(_, dir, _)| dir)
    }

    /// The level whose skills and memories the sheet edits: the fox's, or the company's for You.
    fn own(&self) -> Option<(Level, &PathBuf)> {
        self.levels.first().map(|(level, dir, _)| (*level, dir))
    }

    fn has_fox(&self) -> bool {
        self.dir(Level::Fox).is_some()
    }
}

pub(in crate::shell) struct SkillsSheet {
    pub open: bool,
    /// The fox's id; empty for You (your own shell), whose sheet edits the company and globe.
    pub fox: String,
    /// 0 Skills, 1 Memories.
    pub tab: usize,
    /// Showing Add skill instead of the lists.
    pub adding: bool,
    /// 0 Library, 1 Write new, 2 Import.
    pub add_tab: usize,
    /// Ticked skills in Library, by path.
    pub picked: Vec<PathBuf>,
    pub mode: Mode,
    pub dest: Level,
    pub name: Entity<TextInput>,
    pub description: Entity<TextInput>,
    pub body: Entity<TextInput>,
    pub source: Entity<TextInput>,
    pub memory: Entity<TextInput>,
    /// Narrows the Library list.
    pub filter: Entity<TextInput>,
    pub busy: bool,
    pub error: Option<String>,
    /// What the last action did, such as "Installed review, tdd".
    pub note: Option<String>,
    pub data: SheetData,
}

impl SkillsSheet {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            open: false,
            fox: String::new(),
            tab: 0,
            adding: false,
            add_tab: 0,
            picked: Vec::new(),
            mode: Mode::Link,
            dest: Level::Fox,
            name: cx.new(|cx| TextInput::new(cx).placeholder("e.g. release-notes")),
            description: cx.new(|cx| TextInput::new(cx).placeholder("e.g. How we write release notes")),
            body: cx.new(|cx| Textarea::new(cx).placeholder("The steps, rules and examples the agent should follow.")),
            source: cx.new(|cx| TextInput::new(cx).placeholder("e.g. vercel-labs/agent-skills, a git URL or ~/my-skills")),
            memory: cx.new(|cx| Textarea::new(cx).placeholder("Something this bot should always remember.")),
            filter: cx.new(|cx| TextInput::new(cx).placeholder("Search skills")),
            busy: false,
            error: None,
            note: None,
            data: SheetData::default(),
        }
    }
}

fn level_label(level: Level) -> &'static str {
    match level {
        Level::Fox => "Bot",
        Level::Company => "Company",
        Level::Globe => "Globe",
    }
}

/// What came out of a background change: a note to show, and what to tick in Library.
type Done = Result<(Option<String>, Vec<PathBuf>), String>;

impl Shell {
    /// Opens the sheet for the fox `id`, or for You when `id` is empty.
    pub(in crate::shell) fn open_skills_sheet(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let sheet = &mut self.skills_sheet;
        sheet.open = true;
        sheet.fox = id;
        sheet.tab = 0;
        sheet.adding = false;
        sheet.error = None;
        sheet.note = None;
        for input in [&sheet.memory, &sheet.source] {
            input.update(cx, |input, cx| input.set_text("", window, cx));
        }
        self.reload_sheet();
        cx.notify();
    }

    /// Opens the sheet for the fox `id` straight on Add skill, as the bot page's button does.
    pub(in crate::shell) fn open_skills_sheet_adding(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_skills_sheet(id, window, cx);
        let sheet = &mut self.skills_sheet;
        sheet.adding = true;
        sheet.add_tab = if sheet.data.library.is_empty() && sheet.data.levels.iter().skip(1).all(|(_, _, s)| s.is_empty()) { 2 } else { 0 };
        sheet.picked.clear();
        sheet.mode = Mode::Link;
        sheet.dest = sheet.data.own().map_or(Level::Fox, |(level, _)| level);
    }

    /// Reads the levels' folders again.
    fn reload_sheet(&mut self) {
        let Some(company) = self.current_company() else { return };
        let mut levels = vec![(Level::Company, company.path.clone()), (Level::Globe, company.globe.clone())];
        if !self.skills_sheet.fox.is_empty() {
            let Some(profile) = company.profile(&self.skills_sheet.fox) else { return };
            levels.insert(0, (Level::Fox, profile.path.clone()));
        }
        let home = skills::home();
        self.skills_sheet.data = SheetData {
            levels: levels.iter().map(|(level, dir)| (*level, dir.clone(), skills::level_skills(dir))).collect(),
            library: home.as_deref().map(|home| skills::level_skills(&skills::store(home))).unwrap_or_default(),
            sources: home
                .as_deref()
                .map(|home| skills::read_lock(home).skills.into_iter().map(|(name, entry)| (name, entry.source)).collect())
                .unwrap_or_default(),
            home,
            memories: levels.iter().map(|(level, dir)| (*level, skills::level_memories(dir))).collect(),
        };
    }

    /// Runs `work` off the UI thread, then shows its result and reads everything again.
    fn sheet_work(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Done + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.skills_sheet.busy = true;
        self.skills_sheet.error = None;
        self.skills_sheet.note = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { work() });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.skills_sheet.busy = false;
                match result {
                    Ok((note, picked)) => {
                        this.skills_sheet.note = note;
                        if !picked.is_empty() {
                            this.skills_sheet.picked = picked;
                        }
                        then(this, window, cx);
                    },
                    Err(error) => this.skills_sheet.error = Some(error),
                }
                this.reload_sheet();
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn sheet_open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.skills_sheet.open = false;
        self.open_file(path, window, cx);
    }

    /// "Link to fox" on a skill handed down from the company or the globe.
    fn link_to_fox(&mut self, source: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fox) = self.skills_sheet.data.dir(Level::Fox).cloned() else { return };
        self.sheet_work(window, cx, move || skills::add_skill(&fox, &source, Mode::Link).map(|_| (None, Vec::new())), |_, _, _| {});
    }

    fn remove_from_fox(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fox) = self.skills_sheet.data.own().map(|(_, dir)| dir.clone()) else { return };
        self.sheet_work(window, cx, move || skills::remove_skill(&fox, &name).map(|_| (None, Vec::new())), |_, _, _| {});
    }

    /// The Add view's main button: add the ticked skills, write the new one, or install.
    fn sheet_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sheet = &self.skills_sheet;
        let Some(dest) = sheet.data.dir(sheet.dest).cloned() else { return };
        match sheet.add_tab {
            0 => {
                let picked = sheet.picked.clone();
                let mode = sheet.mode;
                if picked.is_empty() {
                    self.skills_sheet.error = Some("Tick the skills to add.".into());
                    cx.notify();
                    return;
                }
                self.sheet_work(
                    window,
                    cx,
                    move || {
                        let mut errors = Vec::new();
                        for source in &picked {
                            if let Err(error) = skills::add_skill(&dest, source, mode) {
                                errors.push(error);
                            }
                        }
                        if errors.is_empty() { Ok((None, Vec::new())) } else { Err(errors.join(" ")) }
                    },
                    |this, _, _| {
                        this.skills_sheet.adding = false;
                        this.skills_sheet.picked.clear();
                    },
                );
            },
            1 => {
                let name = sheet.name.read(cx).text().trim().to_string();
                let description = sheet.description.read(cx).text().to_string();
                let body = sheet.body.read(cx).text().to_string();
                self.sheet_work(
                    window,
                    cx,
                    move || skills::write_skill(&dest, &name, &description, &body).map(|_| (None, Vec::new())),
                    |this, window, cx| {
                        this.skills_sheet.adding = false;
                        let sheet = &this.skills_sheet;
                        for input in [&sheet.name, &sheet.description, &sheet.body] {
                            input.update(cx, |input, cx| input.set_text("", window, cx));
                        }
                    },
                );
            },
            _ => {
                let Some(home) = sheet.data.home.clone() else {
                    self.skills_sheet.error = Some("No home folder for the library.".into());
                    cx.notify();
                    return;
                };
                let source = sheet.source.read(cx).text().to_string();
                self.sheet_work(
                    window,
                    cx,
                    move || {
                        let path = loomfox_agents::catalog::login_path();
                        let report = skills::install(&home, &source, path.as_deref())?;
                        let note = if report.added.is_empty() {
                            "Nothing new: those skills are already up to date.".to_string()
                        } else {
                            format!(
                                "Installed {} for your runtimes and Loomfox. They're ticked below: add them to the bot.",
                                report.added.join(", ")
                            )
                        };
                        let library = skills::store(&home).join("skills");
                        let picked = report
                            .added
                            .iter()
                            .map(|name| {
                                let dir = library.join(name);
                                let skill_md = dir.join("SKILL.md");
                                if skill_md.is_file() { skill_md } else { dir }
                            })
                            .collect();
                        Ok((Some(note), picked))
                    },
                    |this, _, _| this.skills_sheet.add_tab = 0,
                );
            },
        }
    }

    /// "Choose folder…" in Import: fills the source with the folder.
    fn sheet_choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Import skills".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let text = path.to_string_lossy().to_string();
                this.skills_sheet.source.update(cx, |input, cx| input.set_text(text, window, cx));
            });
        })
        .detach();
    }

    fn remember(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fox) = self.skills_sheet.data.own().map(|(_, dir)| dir.clone()) else { return };
        let text = self.skills_sheet.memory.read(cx).text().to_string();
        self.sheet_work(
            window,
            cx,
            move || skills::add_memory(&fox, &text).map(|_| (Some("Added to MEMORY.md.".into()), Vec::new())),
            |this, window, cx| {
                this.skills_sheet.memory.update(cx, |input, cx| input.set_text("", window, cx));
            },
        );
    }

    pub(in crate::shell) fn skills_sheet_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let sheet = &self.skills_sheet;
        let fox_name = if sheet.fox.is_empty() {
            "You".to_string()
        } else {
            self.current_company()
                .and_then(|company| company.profile(&sheet.fox))
                .map(|profile| profile.name.clone())
                .unwrap_or_else(|| sheet.fox.clone())
        };
        let body = if !sheet.open {
            div().into_any_element()
        } else if sheet.adding {
            self.add_view(&fox_name, theme, cx)
        } else {
            self.list_view(&fox_name, theme, cx)
        };
        let status = div()
            .when_some(sheet.error.clone(), |this, error| {
                this.child(
                    div()
                        .mt_3()
                        .p_2()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(theme.destructive)
                        .text_xs()
                        .text_color(theme.destructive)
                        .child(error),
                )
            })
            .when_some(sheet.note.clone().filter(|note| !note.is_empty()), |this, note| {
                this.child(div().mt_3().text_xs().text_color(theme.muted_foreground).child(note))
            });
        let footer = if sheet.adding {
            let label = match sheet.add_tab {
                0 if sheet.picked.is_empty() => "Add skills".to_string(),
                0 if sheet.picked.len() == 1 => "Add 1 skill".to_string(),
                0 => format!("Add {} skills", sheet.picked.len()),
                1 => "Create skill".into(),
                _ => "Install to library".into(),
            };
            div()
                .flex()
                .gap_2()
                .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ss-footer-", &bounds))
                .child(Button::new("ss-back", "Back").variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| {
                    this.skills_sheet.adding = false;
                    this.skills_sheet.error = None;
                    cx.notify();
                })))
                .child(
                    Button::new("ss-submit", if sheet.busy { "Working…".to_string() } else { label })
                        .disabled(sheet.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.sheet_submit(window, cx))),
                )
        } else {
            div().flex().gap_2().child(Button::new("ss-done", "Done").on_click(cx.listener(|this, _, _, cx| {
                this.skills_sheet.open = false;
                cx.notify();
            })))
        };
        Dialog::new("skills-sheet", sheet.open)
            .width(px(640.0))
            .title(if sheet.adding { format!("Add skill · {fox_name}") } else { format!("{fox_name} · Skills & memories") })
            .description(if sheet.adding {
                "Link a skill to follow its updates, or copy it to change it on its own."
            } else if sheet.fox.is_empty() {
                "What the company and the globe hand down to every bot. Runtimes in your own shell get \
                 your library through ~/.agents/skills."
            } else {
                "What this bot knows: its own, plus what the company and the globe hand down."
            })
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.skills_sheet.open = false;
                    cx.notify();
                }
            }))
            .child(body)
            .child(status)
            .footer(footer)
            .into_any_element()
    }

    fn list_view(&self, fox_name: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let sheet = &self.skills_sheet;
        let data = &sheet.data;
        let skill_count = data.levels.first().map_or(0, |(_, _, skills)| skills.len());
        let memory_count: usize = data.memories.iter().map(|(_, files)| files.len()).sum();
        let tabs = Tabs::new("ss-tab", sheet.tab)
            .tab(format!("Skills · {}", {
                let mut names: Vec<&str> = data.levels.iter().flat_map(|(_, _, s)| s.iter().map(|s| s.name.as_str())).collect();
                names.sort();
                names.dedup();
                names.len()
            }))
            .tab(format!("Memories · {memory_count}"))
            .on_select(cx.listener(|this, ix: &usize, _, cx| {
                this.skills_sheet.tab = *ix;
                cx.notify();
            }));
        let company = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        let blurb = |level: Level| match level {
            Level::Fox => format!("only {fox_name}"),
            Level::Company => format!("every bot in {company}"),
            Level::Globe => "every bot in every company".to_string(),
        };
        let content = if sheet.tab == 0 {
            let mut seen: Vec<String> = Vec::new();
            let mut sections = Vec::new();
            for (level, _, list) in &data.levels {
                let rows: Vec<AnyElement> = list
                    .iter()
                    .enumerate()
                    .map(|(ix, skill)| {
                        // The fox's own link to this very skill isn't another skill hiding it.
                        let linked_from_fox = *level != Level::Fox && fox_links_to(data, skill);
                        let shadowed = seen.contains(&skill.name) && !linked_from_fox;
                        self.skill_row(*level, ix, skill, shadowed, theme, cx)
                    })
                    .collect();
                seen.extend(list.iter().map(|skill| skill.name.clone()));
                let empty = rows.is_empty();
                let probe = format!("ss-row-{}-", level_index(*level));
                sections.push(
                    section(level_label(*level), &blurb(*level), theme)
                        .when(empty, |this| {
                            this.child(div().px_2().text_xs().text_color(theme.muted_foreground).child(match level {
                                Level::Fox if skill_count == 0 => "No skills of its own yet. Add one, or link one from below.",
                                _ => "None.",
                            }))
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .on_children_prepainted(move |bounds, _, _| crate::probe::record_all(&probe, &bounds))
                                .children(rows),
                        )
                        .into_any_element(),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div().flex().justify_end().on_children_prepainted(|bounds, _, _| crate::probe::record_all("ss-add-", &bounds)).child(
                        Button::new("ss-add", "Add skill")
                            .size(ButtonSize::Sm)
                            .leading(icon(PLUS).size(px(14.0)).text_color(theme.primary_foreground))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let sheet = &mut this.skills_sheet;
                                sheet.adding = true;
                                sheet.add_tab = if sheet.data.library.is_empty() && sheet.data.levels.iter().skip(1).all(|(_, _, s)| s.is_empty()) { 2 } else { 0 };
                                sheet.picked.clear();
                                sheet.mode = Mode::Link;
                                sheet.dest = sheet.data.own().map_or(Level::Fox, |(level, _)| level);
                                sheet.error = None;
                                sheet.note = None;
                                cx.notify();
                            })),
                    ),
                )
                .children(sections)
                .into_any_element()
        } else {
            let sections = data.memories.iter().map(|(level, files)| {
                let rows = files.iter().enumerate().map(|(ix, (name, path, preview))| {
                    let path = path.clone();
                    row_frame(("ss-mem", level_index(*level) * 1000 + ix), theme)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::MEDIUM).child(name.clone()))
                                .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(if preview.is_empty() {
                                    "Empty.".to_string()
                                } else {
                                    preview.clone()
                                })),
                        )
                        .child(
                            Button::new(("ss-mem-open", level_index(*level) * 1000 + ix), "Open")
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(move |this, _, window, cx| this.sheet_open_file(path.clone(), window, cx))),
                        )
                        .into_any_element()
                });
                let empty = files.is_empty();
                section(level_label(*level), &blurb(*level), theme)
                    .when(empty, |this| this.child(div().px_2().text_xs().text_color(theme.muted_foreground).child("None.")))
                    .children(rows)
                    .into_any_element()
            });
            div()
                .flex()
                .flex_col()
                .gap_4()
                .children(sections)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(Label::new(if data.has_fox() {
                            format!("Remember (added to {fox_name}'s MEMORY.md)")
                        } else {
                            format!("Remember (added to {company}'s MEMORY.md, for every bot in it)")
                        }))
                        .child(sheet.memory.clone())
                        .child(
                            div().flex().justify_end().child(
                                Button::new("ss-remember", "Remember")
                                    .size(ButtonSize::Sm)
                                    .disabled(sheet.busy)
                                    .on_click(cx.listener(|this, _, window, cx| this.remember(window, cx))),
                            ),
                        ),
                )
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().on_children_prepainted(|bounds, _, _| crate::probe::record_all("ss-tabs-", &bounds)).child(tabs))
            .child(div().id("ss-scroll").max_h(px(420.0)).overflow_y_scroll().child(content))
            .into_any_element()
    }

    fn skill_row(
        &self,
        level: Level,
        ix: usize,
        skill: &LevelSkill,
        shadowed: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = level_index(level) * 1000 + ix;
        let fox_has = self.skills_sheet.data.levels.first().is_some_and(|(_, _, own)| own.iter().any(|s| s.name == skill.name));
        let linked_from_fox = level != Level::Fox && fox_links_to(&self.skills_sheet.data, skill);
        let own = self.skills_sheet.data.own().map(|(level, _)| level);
        let has_fox = self.skills_sheet.data.has_fox();
        let badge = if linked_from_fox {
            Some(Badge::new("linked to bot").variant(BadgeVariant::Secondary))
        } else if skill.broken {
            Some(Badge::new("broken link").variant(BadgeVariant::Destructive))
        } else if shadowed {
            Some(Badge::new("shadowed").variant(BadgeVariant::Secondary))
        } else if skill.link.is_some() {
            Some(Badge::new("linked").variant(BadgeVariant::Outline))
        } else {
            None
        };
        let detail = if skill.broken {
            skill.link.as_ref().map(|target| format!("Points at {}, which is gone.", target.display()))
        } else if shadowed {
            Some("A more specific level has a skill with this name, so that one is used.".into())
        } else {
            skill.description.as_deref().map(short)
        };
        let path = skill.path.clone();
        let name = skill.name.clone();
        let source = skill.path.clone();
        row_frame(("ss-skill", id), theme)
            .when(shadowed, |this| this.opacity(0.6))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_weight(FontWeight::MEDIUM).child(skill.name.clone()))
                            .children(badge),
                    )
                    .when_some(detail, |this, detail| {
                        this.child(div().truncate().text_xs().text_color(theme.muted_foreground).child(detail))
                    }),
            )
            .when(!skill.broken, |this| {
                this.child(
                    Button::new(("ss-open", id), "Open")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(move |this, _, window, cx| this.sheet_open_file(path.clone(), window, cx))),
                )
            })
            .when(own == Some(level), |this| {
                this.child(
                    Button::new(("ss-remove", id), if skill.link.is_some() { "Unlink" } else { "Remove" })
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .disabled(self.skills_sheet.busy)
                        .on_click(cx.listener(move |this, _, window, cx| this.remove_from_fox(name.clone(), window, cx))),
                )
            })
            .when(has_fox && level != Level::Fox && !fox_has && !skill.broken, |this| {
                this.child(
                    Button::new(("ss-link", id), "Link to bot")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .disabled(self.skills_sheet.busy)
                        .on_click(cx.listener(move |this, _, window, cx| this.link_to_fox(source.clone(), window, cx))),
                )
            })
            .into_any_element()
    }

    fn add_view(&self, fox_name: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let sheet = &self.skills_sheet;
        let tabs = Tabs::new("ss-add-tab", sheet.add_tab)
            .tab("Library")
            .tab("Write new")
            .tab("Import")
            .on_select(cx.listener(|this, ix: &usize, _, cx| {
                this.skills_sheet.add_tab = *ix;
                this.skills_sheet.error = None;
                cx.notify();
            }));
        let back = div()
            .id("ss-back-link")
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(|style| style.text_color(theme.foreground))
            .child(icon(ARROW_LEFT).size(px(12.0)).text_color(theme.muted_foreground))
            .child("Skills & memories")
            .on_click(cx.listener(|this, _, _, cx| {
                this.skills_sheet.adding = false;
                cx.notify();
            }));
        let dest = self.dest_choice(fox_name, theme, cx);
        let mut pinned: Vec<AnyElement> = Vec::new();
        let content = match sheet.add_tab {
            0 => {
                let (list, how) = self.library_tab(theme, cx);
                pinned.push(how);
                pinned.push(dest);
                list
            },
            1 => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(div().w(px(200.0)).flex_none().flex().flex_col().gap_2().child(Label::new("Name")).child(sheet.name.clone()))
                        .child(div().flex_1().min_w_0().flex().flex_col().gap_2().child(Label::new("Description")).child(sheet.description.clone())),
                )
                .child(div().flex().flex_col().gap_2().child(Label::new("Instructions")).child(sheet.body.clone()))
                .child(dest)
                .into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(Label::new("From GitHub, a git URL, or a folder"))
                .child(
                    div().flex().gap_2().child(div().flex_1().child(sheet.source.clone())).child(
                        Button::new("ss-choose-folder", "Choose folder…")
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(|this, _, window, cx| this.sheet_choose_folder(window, cx))),
                    ),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(
                    "Runs the skills CLI (npx skills add -g), as skills.sh does: every skill in the source goes \
                     into ~/.agents/skills for the runtimes you use, and into ~/.loomfox/skills. Importing again \
                     updates them, and bots that link to them see the update.",
                ))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(back)
            .child(div().on_children_prepainted(|bounds, _, _| crate::probe::record_all("ss-addtabs-", &bounds)).child(tabs))
            .child(div().id("ss-add-scroll").max_h(px(300.0)).overflow_y_scroll().child(content))
            .when(!pinned.is_empty(), |this| {
                this.child(div().flex().flex_col().gap_3().pt_3().border_t_1().border_color(theme.border).children(pinned))
            })
            .into_any_element()
    }

    /// The Library list, and the How choice that goes under it (outside the scrolling list).
    fn library_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let sheet = &self.skills_sheet;
        let data = &sheet.data;
        let dest_has = data.levels.iter().find(|(l, _, _)| *l == sheet.dest).map(|(_, _, s)| s.clone()).unwrap_or_default();
        let needle = sheet.filter.read(cx).text().trim().to_lowercase();
        let matches = |skill: &LevelSkill| {
            needle.is_empty()
                || skill.name.to_lowercase().contains(&needle)
                || skill.description.as_deref().is_some_and(|text| text.to_lowercase().contains(&needle))
        };
        let mut groups: Vec<(&str, &[LevelSkill])> = vec![("Your library", data.library.as_slice())];
        for (level, _, list) in &data.levels {
            if *level != Level::Fox && *level != sheet.dest {
                groups.push((level_label(*level), list.as_slice()));
            }
        }
        let this = cx.entity().downgrade();
        let mut n = 0usize;
        let sections = groups.into_iter().map(|(label, list)| {
            let rows: Vec<AnyElement> = list
                .iter()
                .filter(|skill| !skill.broken && matches(skill))
                .map(|skill| {
                    n += 1;
                    let there = dest_has.iter().any(|s| s.name == skill.name);
                    let path = skill.path.clone();
                    let checked = sheet.picked.contains(&path);
                    let this = this.clone();
                    Checkbox::new(("ss-pick", n), checked && !there)
                        .label(skill.name.clone())
                        .description(if there {
                            "Already there.".to_string()
                        } else {
                            let source = (label == "Your library").then(|| data.sources.get(&skill.name)).flatten();
                            match (skill.description.as_deref().map(short), source) {
                                (Some(text), Some(source)) => format!("{text} · {source}"),
                                (Some(text), None) => text,
                                (None, Some(source)) => source.clone(),
                                (None, None) => String::new(),
                            }
                        })
                        .disabled(there)
                        .on_toggle(move |on, _, cx| {
                            let on = *on;
                            let path = path.clone();
                            let _ = this.update(cx, |this, cx| {
                                let picked = &mut this.skills_sheet.picked;
                                picked.retain(|p| *p != path);
                                if on {
                                    picked.push(path);
                                }
                                cx.notify();
                            });
                        })
                        .into_any_element()
                })
                .collect();
            let empty = rows.is_empty();
            let probe = format!("ss-pick-{}-", label.to_lowercase().replace(' ', "-"));
            let rows = div()
                .flex()
                .flex_col()
                .gap_2()
                .on_children_prepainted(move |bounds, _, _| crate::probe::record_all(&probe, &bounds))
                .children(rows);
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(label))
                .when(empty, |this| {
                    this.child(div().text_xs().text_color(theme.muted_foreground).child(if !needle.is_empty() {
                        "No match."
                    } else if label == "Your library" {
                        "Empty. Import skills from GitHub or a folder to fill it."
                    } else {
                        "None."
                    }))
                })
                .child(rows)
        });
        let mode = sheet.mode;
        let how = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Label::new("How"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ss-mode-", &bounds))
                    .child(choice("ss-mode-link", "Link", mode == Mode::Link, cx.listener(|this, _, _, cx| {
                        this.skills_sheet.mode = Mode::Link;
                        cx.notify();
                    })))
                    .child(choice("ss-mode-copy", "Copy", mode == Mode::Copy, cx.listener(|this, _, _, cx| {
                        this.skills_sheet.mode = Mode::Copy;
                        cx.notify();
                    }))),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(match mode {
                Mode::Link => "A link follows the original: when it's updated, so is this.",
                Mode::Copy => "A copy is its own: change it freely; updates to the original don't reach it.",
            }));
        (
            div().flex().flex_col().gap_4().child(sheet.filter.clone()).children(sections).into_any_element(),
            how.into_any_element(),
        )
    }

    /// "Add to": the fox, the company or the globe.
    fn dest_choice(&self, _fox_name: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let dest = self.skills_sheet.dest;
        let fox_name = self
            .current_company()
            .and_then(|company| company.profile(&self.skills_sheet.fox))
            .map(|profile| profile.name.clone())
            .unwrap_or_default();
        let company = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        let options = [
            (Level::Fox, fox_name.clone(), format!("Only {fox_name} gets it.")),
            (Level::Company, "Company".to_string(), format!("Every bot in {company} gets it.")),
            (Level::Globe, "Globe".to_string(), "Every bot in every company gets it.".to_string()),
        ];
        let options: Vec<_> =
            options.into_iter().filter(|(level, _, _)| self.skills_sheet.data.dir(*level).is_some()).collect();
        let hint = options.iter().find(|(level, _, _)| *level == dest).map(|(_, _, hint)| hint.clone()).unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Label::new("Add to"))
            .child(div().flex().gap_2().children(options.into_iter().map(|(level, label, _)| {
                choice(("ss-dest", level_index(level)), label, dest == level, cx.listener(move |this, _, _, cx| {
                    this.skills_sheet.dest = level;
                    this.skills_sheet.picked.clear();
                    cx.notify();
                }))
            })))
            .child(div().text_xs().text_color(theme.muted_foreground).child(hint))
            .into_any_element()
    }
}

/// The start of a long description, for one line in a list: up to its first sentence, at most
/// 90 characters.
fn short(text: &str) -> String {
    let sentence = text.split_inclusive(". ").next().unwrap_or(text).trim();
    if sentence.chars().count() <= 90 {
        return sentence.to_string();
    }
    let cut: String = sentence.chars().take(89).collect();
    format!("{}…", cut.trim_end())
}

/// Whether the fox's own skill of this name is a link to `skill`.
fn fox_links_to(data: &SheetData, skill: &LevelSkill) -> bool {
    let canonical = |path: &PathBuf| path.real_path().ok();
    data.levels.first().filter(|(level, _, _)| *level == Level::Fox).is_some_and(|(_, _, own)| {
        own.iter().any(|mine| mine.name == skill.name && mine.link.is_some() && canonical(&mine.entry).is_some() && canonical(&mine.entry) == canonical(&skill.entry))
    })
}

fn level_index(level: Level) -> usize {
    match level {
        Level::Fox => 0,
        Level::Company => 1,
        Level::Globe => 2,
    }
}

/// One option of a small segmented choice.
fn choice(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    on: bool,
    handler: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Button {
    Button::new(id, label)
        .variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
        .size(ButtonSize::Sm)
        .on_click(handler)
}

/// A level's heading ("Bot · only Ren") and the column its rows go in.
fn section(label: &str, blurb: &str, theme: &Theme) -> gpui::Div {
    div().flex().flex_col().gap_1().child(
        div()
            .flex()
            .items_baseline()
            .gap_2()
            .pb_1()
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(label.to_string()))
            .child(div().text_xs().text_color(theme.muted_foreground).child(blurb.to_string())),
    )
}

fn row_frame(id: impl Into<gpui::ElementId>, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py(px(6.0))
        .rounded(px(6.0))
        .hover(|style| style.bg(crate::tokens::brand::panel_raised()))
        .border_1()
        .border_color(theme.border.opacity(0.0))
}
