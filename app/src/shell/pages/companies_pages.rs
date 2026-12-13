//! Companies mode's pages besides Home: Needs you's memory settling and decided rows (the
//! page itself is in `needs_you.rs`, an approval's page in `approval_detail.rs`), a worker's page
//! (Overview and Budget), the org chart with each worker's live task and a reporting-line
//! picker, Skills, and Workflows. Spend is in `spend.rs`.

use gpui::{AnyElement, Context, div, prelude::*};
use loomfox_core::approval::{Approval, Status};

use crate::shell::templates::companies::{
    Page, list_row, probed_wide,
};
use crate::shell::molecules::foxes::{fox_badge, you_avatar};
use crate::shell::Shell;
use crate::tokens::brand;
use crate::data::CompanyView;
use crate::tokens::theme::Theme;

/// "pending" → "Waiting for you", in its color.
fn status_chip(status: Status, theme: &Theme) -> AnyElement {
    let color = match status {
        Status::Approved => brand::success(),
        Status::Declined => theme.destructive,
        Status::ChangesRequested | Status::Snoozed => brand::apricot(),
        Status::Pending => brand::fox_orange(),
    };
    div()
        .flex_none()
        .px_2()
        .py_0p5()
        .rounded_full()
        .text_xs()
        .border_1()
        .border_color(color.opacity(0.5))
        .text_color(color)
        .child(status.label())
        .into_any_element()
}

impl Shell {
    /// Settles run `n`'s memory clash: its version, or the one there now.
    pub(in crate::shell) fn settle_memory(&mut self, n: u32, take_run: bool, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let result = loomfox_core::Company::open(&company)
            .and_then(|view| loomfox_core::dispatch::get(&view, n))
            .ok_or_else(|| format!("Run #{n} is gone."))
            .and_then(|mut run| loomfox_core::dispatch::resolve_conflict(&company, &mut run, take_run));
        self.co.error = result.err();
        self.reload(cx);
        cx.notify();
    }

    pub(in crate::shell) fn decided_row(
        &self,
        ix: usize,
        company: &CompanyView,
        item: &Approval,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let who = loomfox_core::approval::requester_words(&item.requested_by)
            .or_else(|| company.profile(&item.requested_by).map(|fox| fox.name.clone()))
            .unwrap_or(item.requested_by.clone());
        let portrait = company.profile(&item.requested_by).and_then(|fox| fox.portrait.clone());
        let when = item
            .decided_at
            .as_deref()
            .and_then(loomfox_core::time::parse_rfc3339)
            .map(|at| crate::shell::pages::approval_detail::clock(at, loomfox_core::time::now_secs()))
            .unwrap_or_default();
        let n = item.n;
        probed_wide(
            format!("inbox-decided-{ix}"),
            div()
                .id(("inbox-decided", ix))
                .w_full()
                .cursor_pointer()
                .hover(|this| this.bg(theme.accent))
                .child(
                    list_row(fox_badge(&who, portrait.as_ref(), 28.0), &item.title, &format!("{who} · {when}"), theme)
                        // Who decided: always you.
                        .child(you_avatar(18.0, theme))
                        .child(status_chip(item.status, theme)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx))),
        )
    }
}
