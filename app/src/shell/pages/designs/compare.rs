//! Compare, per page: two of its ready versions side by side on the canvas, moving together as
//! you pan and zoom. Compare beside Use starts it with the version Use names and the ready one
//! before it; either side's name changes what it shows, its Use opens the same confirm as the
//! header's ([`super::use_a`]), and Done or Esc ends it. The page's other versions stay where
//! they were.

use gpui::{AnyElement, Context, div, prelude::*};
use loomfox_core::design::{self, VersionState};

use super::{BLUE, CREAM, ORANGE};
use crate::data::DesignView;
use crate::shell::Shell;
use crate::shell::organisms::design_canvas::{CompareChoice, CompareEvent, CompareScene, Tag};
use crate::shell::pages::onboarding::probed;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// What Compare shows: on which design and page, and which two versions, left first.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) struct Comparing {
    pub design: String,
    pub page: String,
    pub left: String,
    pub right: String,
}

/// The page's ready versions, in its order.
fn ready(page: &design::Page) -> Vec<&design::Version> {
    page.versions.iter().filter(|version| version.state == VersionState::Ready).collect()
}

/// The two Compare starts with: `with` (when ready) and the ready version before it (after it,
/// for the first); without one, the newest two. Left is the older.
fn start_pair(page: &design::Page, with: Option<&str>) -> Option<(String, String)> {
    let ready = ready(page);
    if ready.len() < 2 {
        return None;
    }
    let at = with.and_then(|id| ready.iter().position(|version| version.id == id)).unwrap_or(ready.len() - 1);
    let (left, right) = if at == 0 { (0, 1) } else { (at - 1, at) };
    Some((ready[left].id.clone(), ready[right].id.clone()))
}

/// Use's words for `version` in Compare, as the header has them: Use A; once picked, Make the
/// task while its task isn't made; nothing once it is (its tag says it), nor while the
/// design's records can't be read.
fn use_label(view: &DesignView, page: &str, version: &design::Version) -> Option<String> {
    if view.records.is_err() {
        return None;
    }
    if view.picked.get(page) != Some(&version.id) {
        return Some(t!("ds.use", version = version.label.clone()).to_string());
    }
    (!view.tasks.contains_key(page)).then(|| t!("ds.make_task").to_string())
}

impl Shell {
    /// Compare on the shown page, starting with `with` beside another ready version.
    pub(in crate::shell) fn ds_compare_open(&mut self, with: Option<&str>, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(id) = self.shown_design_id(cx) else { return };
        let Some(view) = company.designs.iter().find(|view| view.design.id == id) else { return };
        let Some(page) = super::shown_page(view, self.ds.page.as_deref()) else { return };
        let Some((left, right)) = start_pair(page, with) else { return };
        self.ds.compare = Some(Comparing { design: id, page: page.id.clone(), left, right });
        self.ds.selection = None;
        self.ds.props_open = false;
        // Esc reaches the canvas at once: Compare ends from there.
        self.ds.canvas.read(cx).focus_view();
        cx.notify();
    }

    pub(in crate::shell) fn ds_compare_close(&mut self, cx: &mut Context<Self>) {
        if self.ds.compare.take().is_some() {
            cx.notify();
        }
    }

    /// What was done in Compare on the canvas; anything about a page no longer shown is dropped.
    pub(super) fn ds_compare_event(&mut self, event: &CompareEvent, cx: &mut Context<Self>) {
        let showing = self.ds.compare.as_ref().is_some_and(|comparing| event.scene().ends_with(&format!("/{}/{}", comparing.design, comparing.page)));
        if !showing || !self.ds_showing(event.scene(), cx) {
            return;
        }
        match event {
            CompareEvent::Set { left, right, .. } => {
                let Some(comparing) = self.ds.compare.as_mut() else { return };
                comparing.left = left.clone();
                comparing.right = right.clone();
                cx.notify();
            },
            CompareEvent::End { .. } => self.ds_compare_close(cx),
            CompareEvent::Use { version, .. } => {
                let Some(page) = self.ds.compare.as_ref().map(|comparing| comparing.page.clone()) else { return };
                self.ds_use_open(&page, version, cx);
                // No confirm to say it in (nobody to build it): said on the canvas.
                if self.ds.use_a.is_none()
                    && let Some(why) = self.ds.use_error.take()
                {
                    self.ds_toast(&why, cx);
                }
            },
        }
    }

    /// What the canvas shows of Compare for `page` of `view`: only while both versions are
    /// still ready there.
    pub(super) fn compare_scene(&self, view: &DesignView, page: &design::Page) -> Option<CompareScene> {
        let comparing = self.ds.compare.as_ref().filter(|comparing| comparing.design == view.design.id && comparing.page == page.id)?;
        let ready = ready(page);
        let shown = |id: &str| ready.iter().any(|version| version.id == id);
        if comparing.left == comparing.right || !shown(&comparing.left) || !shown(&comparing.right) {
            return None;
        }
        let picked = view.picked.get(&page.id);
        let choices = ready
            .iter()
            .map(|version| {
                let built = picked == Some(&version.id) && view.tasks.get(&page.id).is_some_and(|(_, done)| *done);
                let tag = if built {
                    Some(Tag { text: t!("ds.built").to_string(), tone: super::on_canvas::tone(CREAM) })
                } else if picked == Some(&version.id) {
                    Some(Tag { text: t!("ds.picked").to_string(), tone: super::on_canvas::tone(BLUE) })
                } else if view.stale.get(&page.id) == Some(&version.id) {
                    Some(Tag { text: t!("ds.changed_since").to_string(), tone: super::on_canvas::tone(ORANGE) })
                } else {
                    None
                };
                CompareChoice {
                    id: version.id.clone(),
                    name: match &version.title {
                        Some(title) => format!("{} · {title}", version.label),
                        None => version.label.clone(),
                    },
                    tag,
                    use_label: use_label(view, &page.id, version),
                }
            })
            .collect();
        Some(CompareScene {
            left: comparing.left.clone(),
            right: comparing.right.clone(),
            choices,
            hint: t!("ds.compare_hint").to_string(),
            done: t!("ds.compare_done").to_string(),
            choose: t!("ds.compare_choose").to_string(),
        })
    }

    /// The header's Compare, beside Use: while the page has two ready versions; pressed again
    /// (or Done, or Esc on the canvas) it ends.
    pub(super) fn compare_button(&self, view: &DesignView, page: &design::Page, cx: &mut Context<Self>) -> Option<AnyElement> {
        if ready(page).len() < 2 {
            return None;
        }
        let on = self.ds.compare.as_ref().is_some_and(|comparing| comparing.design == view.design.id && comparing.page == page.id);
        let variant = if on { ButtonVariant::Secondary } else { ButtonVariant::Outline };
        let button = Button::new("ds-compare", t!("ds.compare").to_string()).variant(variant).size(ButtonSize::Sm).on_click(cx.listener(move |this, _, _, cx| {
            if on {
                this.ds_compare_close(cx);
            } else {
                let with = this.ds.selection.as_ref().map(|selection| selection.version.clone());
                this.ds_compare_open(with.as_deref(), cx);
            }
        }));
        Some(div().flex().child(probed("ds-compare", button)).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(states: &[(&str, VersionState)]) -> design::Page {
        let versions = states
            .iter()
            .map(|(id, state)| design::Version {
                id: (*id).into(),
                label: id.to_uppercase(),
                title: None,
                author: design::Author::Person("you".into()),
                state: *state,
                created: String::new(),
                note: None,
                path: Default::default(),
            })
            .collect();
        design::Page { id: "p".into(), name: "P".into(), order: 0, path: Default::default(), versions }
    }

    #[test]
    fn starts_with_the_version_named_and_the_ready_one_before_it() {
        let ready = VersionState::Ready;
        let page = page(&[("original", ready), ("a", ready), ("b", VersionState::Drawing), ("c", ready)]);
        assert_eq!(start_pair(&page, None), Some(("a".into(), "c".into())), "the newest two ready");
        assert_eq!(start_pair(&page, Some("a")), Some(("original".into(), "a".into())));
        assert_eq!(start_pair(&page, Some("original")), Some(("original".into(), "a".into())), "the first goes with the next");
        assert_eq!(start_pair(&page, Some("b")), Some(("a".into(), "c".into())), "one still drawing is never compared");
        assert_eq!(start_pair(&self::page(&[("a", ready), ("b", VersionState::Failed)]), None), None, "one ready version: nothing to compare");
    }
}
