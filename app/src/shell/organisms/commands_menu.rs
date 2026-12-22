//! The ▷ at the right of each tab strip: the project's quick commands (Orca's). The play side
//! runs the last one run here again; the chevron opens a menu to run, search, add, edit or
//! remove them. They are kept in the project folder's `commands.toml` (see [`crate::commands`]).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, Subscription, Window, div, prelude::*, px};

use crate::shell::Shell;
use crate::tokens::brand;
use crate::commands::{self, Command};
use crate::tokens::icons::{CHEVRON_DOWN, COPY, PENCIL, PLAY, PLUS, TRASH_2, icon};
use crate::panes::PaneId;
use crate::shell::organisms::terminal_view::Launch;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::popover::{Align, Popover, Side};
use crate::ui::tooltip::Tooltip;

/// What a row action does when clicked.
type ClickHandler = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

/// The menu shows a search field from this many commands on, as Orca's.
const SEARCH_FROM: usize = 2;

pub(in crate::shell) struct CommandsUi {
    /// The pane whose menu is open.
    pub open: Option<PaneId>,
    pub(in crate::shell) query: Entity<TextInput>,
    /// Each project folder's commands, read when first needed and again when the menu opens.
    cache: RefCell<HashMap<PathBuf, Vec<Command>>>,
    /// The command last run, by project folder: its label and [`Command::key`].
    last: HashMap<PathBuf, (String, String)>,
    pub form: CommandForm,
    /// A command waiting for the user to read it and confirm: one not run here before, or one
    /// that changed since it last ran.
    pub confirm: Option<Confirm>,
    _query_events: Subscription,
}

pub(in crate::shell) struct Confirm {
    pane: PaneId,
    command: Command,
    /// It changed since it was last run under this label.
    changed: bool,
}

pub(in crate::shell) struct CommandForm {
    pub open: bool,
    /// The command being edited, else a new one.
    editing: Option<usize>,
    project: PathBuf,
    pub(in crate::shell) label: Entity<TextInput>,
    command: Entity<TextInput>,
    enter: bool,
    error: Option<String>,
}

impl CommandsUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let query = cx.new(|cx| TextInput::new(cx).placeholder(t!("commands.search")));
        let query_events = cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change(_) = event {
                cx.notify();
            }
        });
        Self {
            open: None,
            query,
            cache: RefCell::default(),
            last: HashMap::new(),
            confirm: None,
            form: CommandForm {
                open: false,
                editing: None,
                project: PathBuf::new(),
                label: cx.new(|cx| TextInput::new(cx).placeholder(t!("commands.label_placeholder"))),
                command: cx.new(|cx| TextInput::new(cx).placeholder("npm run dev").multi_line(3)),
                enter: true,
                error: None,
            },
            _query_events: query_events,
        }
    }

    fn commands(&self, project: &std::path::Path) -> Vec<Command> {
        self.cache.borrow_mut().entry(project.to_path_buf()).or_insert_with(|| commands::load(project)).clone()
    }
}

impl Shell {
    /// The selected row's project folder, where its `commands.toml` is.
    fn command_project(&self) -> Option<PathBuf> {
        let row = self.selected_row()?;
        Some(self.project_of(row)?.path.clone())
    }

    /// The project's quick commands, for the pane menu too.
    pub(in crate::shell) fn quick_commands(&self) -> Vec<Command> {
        self.command_project().map(|project| self.commands.commands(&project)).unwrap_or_default()
    }

    fn approved(&self, project: &std::path::Path, command: &Command) -> bool {
        let key = project.to_string_lossy();
        self.projects.state.approved_commands.get(key.as_ref()).is_some_and(|keys| keys.contains(&command.key()))
    }

    fn approve(&mut self, project: &std::path::Path, command: &Command) {
        let key = project.to_string_lossy().into_owned();
        self.projects.state.approved_commands.entry(key).or_default().insert(command.key());
        self.projects.state.save();
    }

    /// Runs `command` in pane `pane` if the user has run this exact command here before, else
    /// shows it in full and asks first.
    pub(in crate::shell) fn run_quick(&mut self, pane: PaneId, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.commands.open = None;
        let Some(project) = self.command_project() else { return };
        if self.approved(&project, &command) {
            self.run_approved(pane, command, window, cx);
        } else {
            self.commands.confirm = Some(Confirm { pane, command, changed: false });
            cx.notify();
        }
    }

    /// Opens a new terminal tab in pane `pane`, titled with the command's label, and pastes the
    /// command; only Enter, when it's on, runs it.
    fn run_approved(&mut self, pane: PaneId, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = self.command_project() {
            self.commands.last.insert(project, (command.label.clone(), command.key()));
        }
        self.commands.open = None;
        self.commands.confirm = None;
        self.focus_pane(pane, cx);
        self.new_tab(Launch::Shell, window, cx);
        let Some(tab) = self.layout_mut().and_then(|layout| layout.focused_mut().active_tab_mut()) else { return };
        tab.name = Some(command.label.clone());
        if let Some(view) = tab.terminal() {
            let view = view.read(cx);
            view.paste_text(&command.text());
            if command.enter {
                view.type_text("\r");
            }
        }
        cx.notify();
    }

    /// The play side: the last command again, unless it changed since (then it's shown first).
    fn run_last(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.command_project() else { return };
        let Some((label, key)) = self.commands.last.get(&project).cloned() else {
            return self.open_commands(Some(pane), window, cx);
        };
        let now = self.commands.commands(&project).into_iter().find(|command| command.label == label);
        match now {
            Some(command) if command.key() == key => self.run_quick(pane, command, window, cx),
            Some(command) => {
                self.commands.confirm = Some(Confirm { pane, command, changed: true });
                cx.notify();
            },
            None => self.open_commands(Some(pane), window, cx),
        }
    }

    fn open_commands(&mut self, pane: Option<PaneId>, window: &mut Window, cx: &mut Context<Self>) {
        self.commands.open = pane;
        if pane.is_some() {
            // Edited elsewhere, maybe: read it again.
            if let Some(project) = self.command_project() {
                self.commands.cache.borrow_mut().remove(&project);
            }
            self.commands.query.update(cx, |input, cx| input.set_text("", window, cx));
        }
        cx.notify();
    }

    fn open_command_form(&mut self, editing: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.command_project() else { return };
        let existing = editing.and_then(|ix| self.commands.commands(&project).get(ix).cloned());
        let (label, command, enter) = match &existing {
            Some(existing) => (existing.label.clone(), existing.command.clone(), existing.enter),
            None => (String::new(), String::new(), true),
        };
        self.commands.open = None;
        let form = &mut self.commands.form;
        form.open = true;
        form.editing = existing.map(|_| editing.unwrap_or_default());
        form.project = project;
        form.enter = enter;
        form.error = None;
        form.label.update(cx, |input, cx| input.set_text(label, window, cx));
        form.command.update(cx, |input, cx| input.set_text(command, window, cx));
        let handle = gpui::Focusable::focus_handle(form.label.read(cx), cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn save_command_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = &self.commands.form;
        let command = form.command.read(cx).text().trim().to_string();
        let label = form.label.read(cx).text().trim().to_string();
        if command.is_empty() {
            self.commands.form.error = Some(t!("commands.type_command").into());
            cx.notify();
            return;
        }
        // Without a label, the command's first line names it.
        let label = if label.is_empty() { command.lines().next().unwrap_or_default().to_string() } else { label };
        let project = form.project.clone();
        let mut list = commands::load(&project);
        let new = Command { label, command, enter: form.enter };
        match form.editing.filter(|ix| *ix < list.len()) {
            Some(ix) => list[ix] = new,
            None => list.push(new),
        }
        if let Err(error) = commands::save(&project, &list) {
            self.commands.form.error = Some(t!("commands.couldnt_save", file = commands::FILE, error = error).into());
            cx.notify();
            return;
        }
        // The user just wrote it, as it was saved (control characters taken out).
        if let Some(saved) = commands::load(&project).get(form_ix(&list, self.commands.form.editing)) {
            let saved = saved.clone();
            self.approve(&project, &saved);
        }
        self.commands.cache.borrow_mut().insert(project, list);
        self.commands.form.open = false;
        self.focus_active(window, cx);
        cx.notify();
    }

    fn remove_command(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(project) = self.command_project() else { return };
        let mut list = commands::load(&project);
        if ix >= list.len() {
            return;
        }
        let removed = list.remove(ix);
        if commands::save(&project, &list).is_ok() {
            if self.commands.last.get(&project).is_some_and(|(label, _)| *label == removed.label) {
                self.commands.last.remove(&project);
            }
            self.commands.cache.borrow_mut().insert(project, list);
        }
        cx.notify();
    }

    /// The strip's ▷ split button: run the last command again, or pick one. `compact` (a narrow
    /// pane) shows ▷ alone; the tooltip still names it.
    pub(in crate::shell) fn commands_button(&self, pane: PaneId, compact: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(project) = self.command_project() else { return div().into_any_element() };
        let list = self.commands.commands(&project);
        let last =
            self.commands.last.get(&project).filter(|(label, _)| list.iter().any(|command| &command.label == label));
        let open = self.commands.open == Some(pane);
        let run_label = last.map(|(label, _)| label.clone()).unwrap_or_else(|| t!("commands.run").into());
        let play = div()
            .id(("qc-play", pane as usize))
            .h(px(24.0))
            .max_w(px(160.0))
            .pl_2()
            .pr_1()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded_l(px(6.0))
            .cursor_pointer()
            .text_xs()
            .text_color(theme.muted_foreground)
            .hover(|style| style.bg(brand::panel_raised()))
            .child(icon(PLAY).size(px(12.0)).flex_none().text_color(theme.muted_foreground))
            .when(!compact, |this| this.child(div().truncate().child(run_label)))
            .on_click(cx.listener(move |this, _, window, cx| this.run_last(pane, window, cx)));
        let chevron = div()
            .id(("qc-more", pane as usize))
            .h(px(24.0))
            .w(px(18.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_r(px(6.0))
            .cursor_pointer()
            .text_color(theme.muted_foreground)
            .hover(|style| style.bg(brand::panel_raised()))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let menu = Popover::new(("qc-menu", pane as usize), open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(420.0))
            .padded(false)
            .on_open_change(
                cx.listener(move |this, open: &bool, window, cx| this.open_commands(open.then_some(pane), window, cx)),
            )
            .trigger(
                div()
                    .on_children_prepainted(move |bounds, _, _| {
                        if let Some(bounds) = bounds.first() {
                            crate::probe::record(format!("qc-more-{pane}"), *bounds);
                        }
                    })
                    .child(chevron),
            )
            .when(open, |this| this.child(self.commands_list(pane, &list, theme, cx)));
        div()
            .flex_none()
            .flex()
            .items_center()
            .mr_1()
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(bounds) = bounds.first() {
                    crate::probe::record(format!("qc-play-{pane}"), *bounds);
                }
            })
            .child(Tooltip::new(("qc-play-tip", pane as usize), t!("commands.run_quick")).trigger(play))
            .child(menu)
            .into_any_element()
    }

    fn commands_list(&self, pane: PaneId, list: &[Command], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let query = self.commands.query.read(cx).text().to_string();
        let shown: Vec<(usize, &Command)> =
            list.iter().enumerate().filter(|(_, command)| command.matches(&query)).collect();
        let empty = if list.is_empty() { t!("commands.none_yet") } else { t!("commands.none_match") };
        let action = |name: &'static str,
                      ix: usize,
                      glyph: &'static [u8],
                      tip: gpui::SharedString,
                      theme: &Theme,
                      handler: ClickHandler| {
            Tooltip::new((name, ix), tip).trigger(
                div()
                    .id((name, ix))
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .text_color(theme.muted_foreground)
                    .hover(|style| style.bg(theme.accent))
                    .on_click(handler)
                    .child(icon(glyph).size(px(13.0)).text_color(theme.muted_foreground)),
            )
        };
        let rows = shown.into_iter().map(|(ix, command)| {
            let group = format!("qc-row-{ix}");
            let run = command.clone();
            let copy = command.command.clone();
            div()
                .id(("qc-row", ix))
                .group(group.clone())
                .mx_1()
                .px_2()
                .py_1p5()
                .flex()
                .items_center()
                .gap_3()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|style| style.bg(theme.accent))
                .on_click(cx.listener(move |this, _, window, cx| this.run_quick(pane, run.clone(), window, cx)))
                .child(icon(PLAY).size(px(12.0)).flex_none().text_color(theme.muted_foreground))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_sm().truncate().child(commands::shown(&command.label)))
                        .child(
                            div()
                                .text_xs()
                                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(commands::shown(&command.command.lines().collect::<Vec<_>>().join("; "))),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .gap_0p5()
                        .opacity(0.0)
                        .group_hover(group, |style| style.opacity(1.0))
                        .on_children_prepainted(move |bounds, _, _| {
                            crate::probe::record_all(&format!("qc-action-{ix}-"), &bounds)
                        })
                        .child(action(
                            "qc-copy",
                            ix,
                            COPY,
                            t!("commands.copy").into(),
                            theme,
                            Box::new(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                            })),
                        ))
                        .child(action(
                            "qc-edit",
                            ix,
                            PENCIL,
                            t!("commands.edit").into(),
                            theme,
                            Box::new(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_command_form(Some(ix), window, cx);
                            })),
                        ))
                        .child(action(
                            "qc-remove",
                            ix,
                            TRASH_2,
                            t!("commands.remove").into(),
                            theme,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.remove_command(ix, cx);
                            })),
                        )),
                )
        });
        let rows: Vec<_> = rows.collect();
        div()
            .py_1()
            .flex()
            .flex_col()
            .when(list.len() >= SEARCH_FROM, |this| {
                this.child(
                    div()
                        .px_2()
                        .pb_1()
                        .mb_1()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(self.commands.query.clone()),
                )
            })
            .when(rows.is_empty(), |this| {
                this.child(div().px_3().py_3().text_sm().text_color(theme.muted_foreground).child(empty))
            })
            .child(
                div()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("qc-row-", &bounds))
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .child(div().my_1().h(px(1.0)).bg(theme.border))
            .child(
                div()
                    .on_children_prepainted(|bounds, _, _| {
                        if let Some(bounds) = bounds.first() {
                            crate::probe::record("qc-add", *bounds);
                        }
                    })
                    .child(
                        div()
                            .id("qc-add")
                            .mx_1()
                            .px_2()
                            .py_1p5()
                            .flex()
                            .items_center()
                            .gap_3()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .text_sm()
                            .hover(|style| style.bg(theme.accent))
                            .child(icon(PLUS).size(px(12.0)).text_color(theme.muted_foreground))
                            .child(t!("commands.add"))
                            .on_click(cx.listener(|this, _, window, cx| this.open_command_form(None, window, cx))),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::shell) fn command_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.commands.form;
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("qc-footer-", &bounds))
            .child(Button::new("qc-cancel", t!("common.cancel")).variant(ButtonVariant::Outline).on_click(cx.listener(
                |this, _, _, cx| {
                    this.commands.form.open = false;
                    cx.notify();
                },
            )))
            .child(
                Button::new("qc-save", t!("common.save"))
                    .on_click(cx.listener(|this, _, window, cx| this.save_command_form(window, cx))),
            );
        let field = |label: std::borrow::Cow<'static, str>, input: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).child(label))
                .child(input)
        };
        Dialog::new("quick-command", form.open)
            .width(px(440.0))
            .title(if form.editing.is_some() { t!("commands.edit_title") } else { t!("commands.add_title") })
            .description(t!("commands.saved_for_everyone", file = commands::FILE))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.commands.form.open = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("qc-field-", &bounds))
                    .child(field(t!("commands.label"), form.label.clone().into_any_element()))
                    .child(field(t!("commands.command"), form.command.clone().into_any_element()))
                    .child(Checkbox::new("qc-enter", form.enter).label(t!("commands.append_enter")).on_toggle(
                        cx.listener(|this, on: &bool, _, cx| {
                            this.commands.form.enter = *on;
                            cx.notify();
                        }),
                    ))
                    .when_some(form.error.clone(), |this, error| {
                        this.child(div().text_sm().text_color(theme.destructive).child(error))
                    }),
            )
            .footer(footer)
            .into_any_element()
    }
}

/// Where the form's command is in `list` after saving: the one edited, else the last.
fn form_ix(list: &[Command], editing: Option<usize>) -> usize {
    editing.filter(|ix| *ix < list.len()).unwrap_or(list.len().saturating_sub(1))
}

impl Shell {
    /// Shows a command in full before its first run here, or after it changed.
    pub(in crate::shell) fn command_confirm_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let confirm = self.commands.confirm.as_ref();
        let (title, description, text, enter) = match confirm {
            Some(confirm) => {
                let label = commands::shown(&confirm.command.label);
                let description = if confirm.changed {
                    t!(
                        "commands.changed_since", label = label,
                        file = commands::FILE
                    ).into()
                } else {
                    t!("commands.first_time", label = label).into()
                };
                let title = if confirm.changed { t!("commands.run_changed") } else { t!("commands.run_this") };
                (title, description, commands::shown(&confirm.command.text()), confirm.command.enter)
            },
            None => (t!("commands.run_this"), String::new(), String::new(), true),
        };
        // Lookalikes: letters outside ASCII that read as ASCII ones.
        let unusual = confirm.map(|confirm| commands::non_ascii(&confirm.command.text())).unwrap_or_default();
        let unusual = (!unusual.is_empty()).then(|| {
            let list: Vec<String> =
                unusual.iter().map(|c| format!("\u{201c}{c}\u{201d} U+{:04X}", *c as u32)).collect();
            t!("commands.non_ascii", chars = list.join(", ")).to_string()
        });
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("qc-confirm-", &bounds))
            .child(Button::new("qc-confirm-cancel", t!("common.cancel")).variant(ButtonVariant::Outline).on_click(cx.listener(
                |this, _, _, cx| {
                    this.commands.confirm = None;
                    cx.notify();
                },
            )))
            .child(Button::new("qc-confirm-run", t!("commands.run")).on_click(cx.listener(|this, _, window, cx| {
                let Some(confirm) = this.commands.confirm.take() else { return };
                if let Some(project) = this.command_project() {
                    this.approve(&project, &confirm.command);
                }
                this.run_approved(confirm.pane, confirm.command, window, cx);
            })));
        Dialog::new("quick-command-confirm", confirm.is_some())
            .width(px(480.0))
            .title(title)
            .description(description)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.commands.confirm = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(6.0))
                            .bg(theme.muted)
                            .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                            .text_sm()
                            .child(text),
                    )
                    .when_some(unusual, |this, unusual| {
                        this.child(div().text_xs().text_color(theme.destructive).child(unusual))
                    })
                    .child(div().text_xs().text_color(theme.muted_foreground).child(if enter {
                        t!("commands.runs_on_paste")
                    } else {
                        t!("commands.pasted_no_enter")
                    })),
            )
            .footer(footer)
            .into_any_element()
    }
}
