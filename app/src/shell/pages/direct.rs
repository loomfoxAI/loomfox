//! Direct › the lead: your conversation with the company's lead about a workflow, the draft
//! beside it. The same conversation opens at the side of a channel from Draft a workflow.
//! Direct › any other worker: the same chat without the draft, one no-tools answer per message.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};

use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::molecules::foxes::LinkLook;
use crate::shell::organisms::workflow_chat::{lead_of, role_label};
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{Page, quiet};
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::scroll_area::ScrollArea;

impl Shell {
    /// How many workers' rows Direct shows before "More".
    pub(in crate::shell) const DIRECT_SHOWN: usize = 3;

    /// The Direct section's worker rows: the lead first, then every other hired
    /// worker; past [`Self::DIRECT_SHOWN`] they fold under More.
    pub(in crate::shell) fn direct_rows(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let lead = lead_of(company);
        let workers: Vec<&FoxView> = lead
            .into_iter()
            .chain(company.profiles.iter().filter(|fox| !fox.pending && lead.is_none_or(|lead| lead.id != fox.id)))
            .collect();
        let total = workers.len();
        // What waits in the folded rows shows on More.
        let folded: usize =
            workers.iter().skip(Self::DIRECT_SHOWN).map(|fox| self.unread(company, &loomfox_core::unread::direct_key(&fox.id))).sum();
        let shown = if self.direct.more { total } else { total.min(Self::DIRECT_SHOWN) };
        // Keyed by worker, so one just hired comes in (8px down, fading) and the rest stay.
        let mut rows: Vec<(String, AnyElement)> = workers
            .into_iter()
            .take(shown)
            .enumerate()
            .map(|(ix, fox)| {
                let is_lead = lead.is_some_and(|lead| lead.id == fox.id);
                let selected = self.co.page == Page::Direct(fox.id.clone());
                let id = fox.id.clone();
                let probe = if is_lead { "co-direct-lead".to_string() } else { format!("co-direct-{ix}") };
                let unread = self.unread(company, &loomfox_core::unread::direct_key(&fox.id));
                let row = probed(
                    probe.clone(),
                    div()
                        .id(SharedString::from(probe))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .when(selected, |this| this.bg(theme.accent).text_color(theme.accent_foreground))
                        .hover(|this| this.bg(theme.accent))
                        .child(crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 18.0))
                        .child(div().truncate().child(fox.name.clone()))
                        .child(div().flex_1())
                        .children(crate::shell::templates::companies::unread_badge(unread, format!("co-unread-dm-{}", fox.id), cx))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_direct(id.clone(), cx))),
                );
                (fox.id.clone(), row)
            })
            .collect();
        if total > Self::DIRECT_SHOWN {
            let label = if self.direct.more { t!("dm.fewer").to_string() } else { t!("dm.more", n = total - Self::DIRECT_SHOWN).into_owned() };
            rows.push(("more".to_string(), probed(
                "co-direct-more",
                div()
                    .id("co-direct-more")
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(|this| this.text_color(theme.foreground))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(label))
                    .children(if self.direct.more { None } else { crate::shell::templates::companies::unread_badge(folded, "co-unread-more".to_string(), cx) })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.direct.more = !this.direct.more;
                        cx.notify();
                    })),
            )));
        }
        vec![crate::shell::atoms::list_motion::motion_list(&format!("direct-{}", company.path.display()), rows, cx)]
    }

    /// The conversation's page: the chat, and the draft at the right.
    pub(in crate::shell) fn direct_page(&self, company: &CompanyView, fox: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        // Another company's conversation is never drawn here.
        if self.direct.company != company.path || self.direct.fox != fox {
            return div().into_any_element();
        }
        // The lead's page has the draft beside it only while you are drafting a workflow.
        if lead_of(company).is_none_or(|lead| lead.id != fox) || !self.direct_drafting() {
            return self.worker_dm_page(company, fox, theme, cx);
        }
        let Some(lead) = lead_of(company) else { return quiet(&t!("dm.gone"), theme) };
        let role = lead.role.as_deref().map(role_label).unwrap_or_else(|| "lead".into());
        let header = dm_header(
            self.bot_link("dm-face", &lead.id, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&lead.name, lead.portrait.as_ref(), 28.0), cx),
            self.bot_link("dm-name", &lead.id, LinkLook::Name, lead.name.clone(), cx),
            t!("dm.lead_line", role = role, id = lead.id).into_owned(),
            theme,
        );
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.direct_chat(lead, false, theme, cx))
                    // A task being drafted takes the workflow draft's place until you close it.
                    .child(self.chat_task_draft_panel(company, theme, cx).unwrap_or_else(|| {
                        div()
                            .flex_none()
                            .w(px(440.0))
                            .h_full()
                            .border_l_1()
                            .border_color(theme.border)
                            .bg(brand::panel())
                            .child(ScrollArea::new("dm-draft-scroll").h_full().child(div().p_5().child(self.direct_draft_panel(company, theme, cx))))
                            .into_any_element()
                    })),
            )
            .into_any_element()
    }

    /// Direct › a worker other than the lead: who it is, and the conversation.
    fn worker_dm_page(&self, company: &CompanyView, fox: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(worker) = company.profile(fox).filter(|worker| !worker.pending) else {
            return quiet(&t!("dm.gone_bot"), theme);
        };
        let mut line = worker.role.as_deref().map(|role| format!("{} · ", role_label(role))).unwrap_or_default();
        line.push_str(&t!("dm.worker_line"));
        let header = dm_header(
            self.bot_link("dm-face", &worker.id, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&worker.name, worker.portrait.as_ref(), 28.0), cx),
            self.bot_link("dm-name", &worker.id, LinkLook::Name, worker.name.clone(), cx),
            line,
            theme,
        );
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().flex().child(self.direct_chat(worker, false, theme, cx)).children(self.chat_task_draft_panel(company, theme, cx)))
            .into_any_element()
    }

    /// Draft a workflow at the side of a channel: the draft above, the conversation below.
    pub(in crate::shell) fn direct_side_panel(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lead = lead_of(company).filter(|lead| lead.id == self.direct.fox)?;
        Some(probed(
            "dm-side",
            div()
                .flex_none()
                .w(px(400.0))
                .h_full()
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_4()
                        .py_3()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_2()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("dm.draft_workflow").to_string()))
                                .child(div().text_xs().text_color(theme.muted_foreground).child(t!("dm.with", name = lead.name).into_owned())),
                        )
                        .child(probed(
                            "dm-side-close",
                            Button::new("dm-side-close", t!("dm.close").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.direct.side = None;
                                    cx.notify();
                                },
                            )),
                        )),
                )
                .child(
                    div()
                        .flex_none()
                        .max_h(px(420.0))
                        .child(ScrollArea::new("dm-side-draft").child(div().p_3().child(self.direct_draft_panel(company, theme, cx)))),
                )
                .child(self.direct_chat(lead, true, theme, cx)),
        ))
    }
}

/// A Direct page's header: a face, the name, and one line under it.
pub(in crate::shell) fn dm_header(face: AnyElement, name: impl IntoElement, line: String, theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_3()
        .px(px(crate::shell::templates::companies::PAGE_X))
        .py_3()
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_none().child(face))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(line)),
        )
}
