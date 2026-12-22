//! The left panel's two small forms. New empty project asks for a name only (bots build the
//! rest), joining the group its menu was opened from. New group is named inline at the end of
//! the groups; moving projects in is optional, and a group made empty stays until Ungroup.

use std::collections::BTreeSet;

use gpui::{AnyElement, Context, Entity, Focusable, FontWeight, SharedString, Window, div, prelude::*, px};

use crate::shell::Shell;
use crate::shell::organisms::tasks::SourceChoice;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{PLUS, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::input::TextInput;

pub(in crate::shell) struct ProjectForms {
    /// New empty project: open, its name, and the group it joins.
    pub empty_open: bool,
    pub empty_name: Entity<TextInput>,
    pub empty_group: Option<usize>,
    /// New group, while it is being named: the ids of the projects ticked to move in.
    pub group_open: bool,
    pub group_name: Entity<TextInput>,
    pub group_picked: BTreeSet<String>,
}

impl ProjectForms {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            empty_open: false,
            empty_name: cx.new(|cx| TextInput::new(cx).placeholder(t!("forms.project_name"))),
            empty_group: None,
            group_open: false,
            group_name: cx.new(|cx| TextInput::new(cx).bare().placeholder(t!("sidebar.new_group"))),
            group_picked: BTreeSet::new(),
        }
    }
}

/// A new group's name: what was typed, else "New group".
fn group_name_or_default(typed: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() { t!("sidebar.new_group").into() } else { typed.to_string() }
}

/// What New group's button says: it makes an empty group, or moves the ticked projects in.
fn create_group_label(picked: usize) -> String {
    match picked {
        0 => t!("forms.create_empty_group").into(),
        1 => t!("forms.create_with_one").into(),
        n => t!("forms.create_with_n", count = n).into(),
    }
}

impl Shell {
    /// New empty project, joining `group` (None: no group).
    pub(crate) fn open_empty_project(&mut self, group: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let forms = &mut self.projects.forms;
        forms.empty_open = true;
        forms.empty_group = group;
        forms.empty_name.update(cx, |input, cx| input.set_text("", window, cx));
        self.tasks.new_project.error = None;
        let handle = forms.empty_name.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Create: an empty project (a fresh git repository) with that name, in the group.
    fn create_empty_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.projects.forms.empty_name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.tasks.new_project.error = Some(t!("add.name_the_project").into());
            cx.notify();
            return;
        }
        let form = &mut self.tasks.new_project;
        form.source = SourceChoice::NewRepo;
        form.kind = loomfox_core::project::ProjectKind::Code;
        form.open = false;
        form.trust_hooks = false;
        form.name.update(cx, |input, cx| input.set_text(name, window, cx));
        self.projects.add_to_group = self.projects.forms.empty_group;
        self.create_project(window, cx);
    }

    pub(in crate::shell) fn empty_project_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let forms = &self.projects.forms;
        let busy = self.tasks.new_project.busy && forms.empty_open;
        let group = forms.empty_group.and_then(|ix| self.company_ui().groups.get(ix).map(|group| group.name.clone()));
        let company = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        let place = match group {
            Some(group) => String::from(t!("forms.in_group_company", group = group, company = company)),
            None => String::from(t!("forms.in_company", company = company)),
        };
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("empty-footer-", &bounds))
            .child(Button::new("empty-cancel", t!("common.cancel")).variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| {
                this.projects.forms.empty_open = false;
                cx.notify();
            })))
            .child({
                let this = cx.entity().downgrade();
                crate::shell::pages::onboarding::pill_button("empty-create", if busy { t!("forms.creating") } else { t!("forms.create") }.to_string(), false, move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if !this.tasks.new_project.busy {
                            this.create_empty_project(window, cx);
                        }
                    });
                })
            });
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().text_size(px(16.0)).font_weight(FontWeight::BOLD).child(t!("plus.new_empty_project")))
            .child(
                div()
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" && !this.tasks.new_project.busy {
                            this.create_empty_project(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(crate::shell::templates::companies::probed_wide("empty-name", div().w_full().child(forms.empty_name.clone()))),
            )
            .child(div().text_sm().text_color(theme.muted_foreground).child(place))
            .when_some(self.tasks.new_project.error.clone().filter(|_| forms.empty_open), |this, error| {
                this.child(crate::shell::organisms::tasks::error_box(error, theme))
            });
        Dialog::new("empty-project", forms.empty_open)
            .width(px(440.0))
            .initial_focus(forms.empty_name.read(cx).focus_handle(cx))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.projects.forms.empty_open = false;
                    cx.notify();
                }
            }))
            .child(body)
            .footer(footer)
            .into_any_element()
    }

    /// New group: the inline form at the end of the groups, its name field focused.
    pub(crate) fn open_new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let forms = &mut self.projects.forms;
        forms.group_open = true;
        forms.group_picked.clear();
        forms.group_name.update(cx, |input, cx| input.set_text("", window, cx));
        let handle = forms.group_name.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Create: the group, kept even with nothing in it, and the ticked projects moved in.
    fn create_new_group(&mut self, cx: &mut Context<Self>) {
        let forms = &mut self.projects.forms;
        let name = group_name_or_default(&forms.group_name.read(cx).text());
        let picked: Vec<String> = std::mem::take(&mut forms.group_picked).into_iter().collect();
        forms.group_open = false;
        self.update_company_ui(
            move |ui| {
                let at = ui.new_group(&name);
                for id in &picked {
                    ui.move_to_group(id, Some(at));
                }
            },
            cx,
        );
        cx.notify();
    }

    /// The New group form: its name, the projects that may move in (each with the group it is
    /// in now), and Cancel / Create.
    pub(in crate::shell) fn new_group_form(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let forms = &self.projects.forms;
        if !forms.group_open {
            return None;
        }
        let company = self.current_company()?;
        let ui = self.company_ui();
        // Those in no group first, as they are the likeliest to move.
        let mut listed = self.left_listed();
        listed.sort_by_key(|ix| ui.group_of(&company.projects[*ix].id).is_some());
        let rows = listed.into_iter().map(|ix| {
            let project = &company.projects[ix];
            let id = project.id.clone();
            let on = forms.group_picked.contains(&id);
            let now = ui.group_of(&id).and_then(|group| ui.groups.get(group)).map(|group| group.name.clone()).unwrap_or_else(|| t!("sidebar.no_group").into());
            probed(
                format!("new-group-pick-{ix}"),
                div()
                    .id(("new-group-pick", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(4.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(brand::panel_raised()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let picked = &mut this.projects.forms.group_picked;
                        if !picked.remove(&id) {
                            picked.insert(id.clone());
                        }
                        cx.notify();
                    }))
                    .child(Checkbox::new(SharedString::from(format!("new-group-box-{ix}")), on))
                    .child(crate::shell::molecules::project_tile::project_tile(project, 18.0))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).child(project.name.clone()))
                    .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(now)),
            )
        });
        let label = create_group_label(forms.group_picked.len());
        let form = div()
            .absolute()
            .left(px(10.0))
            .right(px(10.0))
            .bottom(px(12.0))
            .p(px(12.0))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .occlude()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                "enter" => {
                    this.create_new_group(cx);
                    cx.stop_propagation();
                },
                "escape" => {
                    this.projects.forms.group_open = false;
                    cx.notify();
                    cx.stop_propagation();
                },
                _ => {},
            }))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_1()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(brand::fox_orange())
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::shell::templates::companies::probed_wide("new-group-name", div().w_full().child(forms.group_name.clone()))),
                    )
                    .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(t!("forms.in_name", name = company.name))),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(t!("forms.move_in_now")))
            .child(div().id("new-group-list").max_h(px(200.0)).overflow_y_scroll().flex().flex_col().children(rows))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("new-group-footer-", &bounds))
                    .child(Button::new("new-group-cancel", t!("common.cancel")).variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| {
                        this.projects.forms.group_open = false;
                        cx.notify();
                    })))
                    .child({
                        let this = cx.entity().downgrade();
                        crate::shell::pages::onboarding::pill_button("new-group-create", label, false, move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| this.create_new_group(cx));
                        })
                    }),
            );
        Some(form.into_any_element())
    }

    /// Under an empty group's header: Add a project, which opens New empty project in it.
    pub(in crate::shell) fn empty_group_hint(&self, group: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        probed(
            format!("group-add-{group}"),
            div()
                .id(("group-add", group))
                .ml(px(9.0))
                .mb(px(4.0))
                .pl(px(16.0))
                .py(px(5.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .border_l_1()
                .border_color(theme.border)
                .rounded_r(px(6.0))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(theme.muted_foreground)
                .hover(|style| style.bg(brand::panel_raised()).text_color(theme.foreground))
                .on_click(cx.listener(move |this, _, window, cx| this.open_empty_project(Some(group), window, cx)))
                .child(icon(PLUS).size(px(12.0)).text_color(theme.muted_foreground))
                .child(t!("forms.add_a_project")),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{create_group_label, group_name_or_default};

    #[test]
    fn a_new_group_is_named_or_called_new_group() {
        assert_eq!(group_name_or_default("  Clients "), "Clients");
        assert_eq!(group_name_or_default("   "), "New group");
    }

    #[test]
    fn create_says_whether_the_group_starts_empty() {
        assert_eq!(create_group_label(0), "Create empty group");
        assert_eq!(create_group_label(1), "Create with 1 project");
        assert_eq!(create_group_label(3), "Create with 3 projects");
    }
}
