//! A company's Connectors page in Companies mode: the connectors its bots can be given (the
//! company's own, and its globe's with a switch for this company), and beside them Usage this
//! month: each usable connector with a usage source (see `loomfox_core::connector_usage`), in its
//! service's own unit. Model tokens are on Spend. Add MCP server opens the custom server form and
//! the built-in list ([`Shell::connector_parts`]).
//!
//! The files are read off the UI thread ([`Shell::load_connectors`]) when the page opens and on
//! every refresh while it is shown (which also follows each change made here); the page draws
//! what was read last.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui::{AnyElement, Context, Div, FontWeight, Hsla, SharedString, div, prelude::*, px};
use loomfox_core::connector_usage::{self, Source, Usage};
use loomfox_core::worker::{self, Connector};

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{page_scroll, quiet};
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// A bordered card: its title (and a line under it), an optional control on the right.
fn card(title: &'static str, line: Option<String>, control: Option<AnyElement>, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(brand::panel_raised())
        .child(
            div()
                .flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .children(line.map(|line| div().text_xs().text_color(theme.muted_foreground).child(line))),
                )
                .children(control),
        )
}

/// A small upper-case status pill.
fn pill(text: &'static str, color: Hsla) -> Div {
    div()
        .flex_none()
        .px_2()
        .py_0p5()
        .rounded_full()
        .border_1()
        .border_color(color.opacity(0.5))
        .bg(color.opacity(0.1))
        .text_color(color)
        .text_size(px(10.0))
        .child(text)
}

/// A change to one connector of a company, by id.
type ConnectorChange = fn(&std::path::Path, &str) -> Result<(), String>;

/// What the page shows of one company, read off the UI thread.
pub(in crate::shell) struct ConnectorsData {
    pub company: PathBuf,
    /// The company's own connectors.
    pub own: Vec<Connector>,
    /// Its globe's, less the ones the company has of its own.
    pub globe: Vec<Connector>,
    /// The globe's connectors switched on for this company, by id.
    pub shared: Vec<String>,
    /// The usable connectors with a usage source, and what was last read for each (by id).
    pub metered: Vec<(Connector, Source)>,
    pub usage: BTreeMap<String, Usage>,
}

/// A usage reading older than this is read again when the page opens.
const STALE_SECS: u64 = 60 * 60;

/// An amount as people write it: "1,240", "742.5", "5.63".
pub(in crate::shell) fn amount(n: f64) -> String {
    let rounded = (n * 100.0).round() / 100.0;
    let whole = rounded.trunc().abs() as u64;
    let digits = whole.to_string();
    let mut grouped = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let cents = ((rounded.abs() - whole as f64) * 100.0).round() as u64;
    let sign = if rounded < 0.0 { "-" } else { "" };
    match cents {
        0 => format!("{sign}{grouped}"),
        c if c.is_multiple_of(10) => format!("{sign}{grouped}.{}", c / 10),
        c => format!("{sign}{grouped}.{c:02}"),
    }
}

/// The bar's share: used of used plus left, or nothing when the service doesn't say what's left.
pub(in crate::shell) fn share(usage: &Usage) -> Option<f32> {
    let left = usage.left?;
    let total = usage.used + left;
    (total > 0.0).then(|| (usage.used / total).clamp(0.0, 1.0) as f32)
}

impl ConnectorsData {
    fn read(company: PathBuf) -> Self {
        let own = worker::connectors(&company);
        let globe = worker::globe_of(&company)
            .map(|globe| worker::globe_connectors(&globe))
            .unwrap_or_default()
            .into_iter()
            .filter(|c| !own.iter().any(|o| o.id == c.id))
            .collect();
        let metered = worker::usable_connectors(&company)
            .into_iter()
            .filter_map(|connector| connector_usage::source_of(&connector).map(|source| (connector, source)))
            .collect();
        ConnectorsData {
            metered,
            usage: connector_usage::cached(&company),
            shared: worker::shared_on(&company),
            own,
            globe,
            company,
        }
    }
}

impl Shell {
    /// Reads the current company's connectors off the UI thread; kept
    /// only if that company is still the one shown.
    pub(in crate::shell) fn load_connectors(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        let read = cx.background_spawn({
            let path = path.clone();
            async move { ConnectorsData::read(path) }
        });
        cx.spawn(async move |this, cx| {
            let data = read.await;
            let _ = this.update(cx, |this, cx| {
                if this.current_company().is_some_and(|company| company.path == path) {
                    // Readings never taken, or old, are read again (once at a time).
                    let now = loomfox_core::time::now_secs();
                    let stale: Vec<(String, Source)> = data
                        .metered
                        .iter()
                        .filter(|(c, _)| data.usage.get(&c.id).is_none_or(|u| now.saturating_sub(u.checked) > STALE_SECS))
                        .filter(|(c, _)| !this.co.usage_errors.contains_key(&(path.clone(), c.id.clone())))
                        .map(|(c, source)| (c.id.clone(), *source))
                        .collect();
                    this.co.connectors = Some(data);
                    for (id, source) in stale {
                        this.refresh_usage(id, source, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reads connector `id`'s usage from `source` off the UI thread, keeps it in the company's
    /// cache, then reads the page again. A failure stays on its row until the next Refresh.
    fn refresh_usage(&mut self, id: String, source: Source, cx: &mut Context<Self>) {
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        let key = (path.clone(), id.clone());
        if !self.co.usage_reading.insert(key.clone()) {
            return;
        }
        self.co.usage_errors.remove(&key);
        cx.notify();
        let job = cx.background_spawn({
            let path = path.clone();
            async move {
                let usage = connector_usage::read(source, loomfox_core::time::now_secs())?;
                connector_usage::remember(&path, &id, &usage)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.co.usage_reading.remove(&key);
                if let Err(error) = result {
                    this.co.usage_errors.insert(key, error);
                }
                this.load_connectors(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::shell) fn company_connectors_page(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Connectors"))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(company.name.clone()))
            .child(probed(
                "connectors-add-mcp",
                // The board's white pill; Close while the form is open.
                crate::shell::pages::onboarding::pill_button(
                    "connectors-add-mcp",
                    if self.ws.mcp_open { "Close".into() } else { "Add MCP server".into() },
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.ws.mcp_open = !this.ws.mcp_open;
                        this.ws.error = None;
                        this.ws.notice = None;
                        cx.notify();
                    }),
                ),
            ));

        let add_card = if self.ws.mcp_open {
            self.connector_parts(theme, cx).map(|parts| {
                card("Add MCP server", Some("A name, and a command to run or an https:// URL. Then give it to bots in their settings.".into()), None, theme)
                    .child(parts.custom)
                    // The catalog's servers, under the custom one.
                    .child(div().mt_2().pt_2().border_t_1().border_color(theme.border).flex().flex_col().children(parts.listed))
            })
        } else {
            None
        };

        let data = self.co.connectors.as_ref().filter(|data| data.company == company.path);
        let list = match data {
            // Two columns, as on the board: the connectors, then their usage.
            Some(data) => div()
                .flex()
                .items_start()
                .gap_4()
                .child(div().flex_1().min_w_0().child(self.connectors_card(company, data, theme, cx)))
                .child(div().flex_1().min_w_0().child(self.usage_card(company, data, theme, cx)))
                .into_any_element(),
            None => quiet("Loading…", theme),
        };

        page_scroll(
            "connectors-scroll",
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(header)
                .children(add_card)
                .when(!self.ws.mcp_open, |this| {
                    this.children(self.ws.error.clone().map(|error| div().text_xs().text_color(theme.destructive).child(error)))
                })
                .child(list),
        )
    }

    /// The company's own connectors, then its globe's: who has each, and for the globe's a switch
    /// for this company. Whether a server is signed in isn't something Loomfox can tell.
    fn connectors_card(&self, company: &CompanyView, data: &ConnectorsData, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (own, globe, shared) = (&data.own, &data.globe, &data.shared);
        let users = |id: &str| -> Vec<String> {
            company.profiles.iter().filter(|p| p.connectors.iter().any(|c| c == id)).map(|p| p.name.clone()).collect()
        };
        let line = |from: &str, users: Vec<String>| {
            if users.is_empty() { format!("{from} · no bot has it") } else { format!("{from} · {}", users.join(", ")) }
        };
        let row = |connector: &Connector, line: String, controls: Vec<AnyElement>| {
            // A row of the card's list, parted by hairlines: no box inside the card.
            div()
                .flex()
                .items_center()
                .gap_3()
                .py(px(10.0))
                .child(crate::shell::atoms::logos::connector_logo(connector, 28.0))
                // Name, where it comes from and who has it, then its state, on one line.
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_none().text_sm().font_weight(FontWeight::SEMIBOLD).child(connector.name.clone()))
                        .child(div().min_w_0().truncate().text_sm().text_color(theme.muted_foreground).child(line))
                        // Its state and buttons keep the card's right edge, row under row.
                        .child(div().flex_1())
                        .child(div().flex().flex_none().items_center().gap_1().children(controls)),
                )
                .into_any_element()
        };
        // A Share or Remove button: runs `change` on this connector's id.
        let ghost = |probe: String, label: &'static str, id: String, change: ConnectorChange, cx: &mut Context<Self>| {
            probed(
                probe.clone(),
                Button::new(SharedString::from(probe), label).variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let id = id.clone();
                        this.ws_save(&t!("ws.what_connectors"), cx, move |co, _| change(co, &id));
                    },
                )),
            )
        };

        let mut rows = Vec::new();
        for (ix, connector) in own.iter().enumerate() {
            let has = users(&connector.id);
            let count = if has.is_empty() { pill("no bot", theme.muted_foreground) } else { pill("given", brand::success()) };
            let controls = vec![
                count.into_any_element(),
                ghost(format!("connectors-share-{ix}"), "Share", connector.id.clone(), worker::share_with_globe, cx),
                ghost(format!("connectors-remove-{ix}"), "Remove", connector.id.clone(), worker::remove_connector, cx),
            ];
            rows.push(row(connector, line("This company", has), controls));
        }
        for (ix, connector) in globe.iter().enumerate() {
            let on = shared.contains(&connector.id);
            let id = connector.id.clone();
            let toggle = div()
                .id(("connectors-shared", ix))
                .cursor_pointer()
                .child(if on { pill("switched on", brand::ready()) } else { pill("off here", brand::fox_orange()) })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.ws_save(&t!("ws.what_connectors"), cx, move |co, _| worker::set_shared(co, &id, !on));
                }));
            let from = if on { line("Shared from your globe", users(&connector.id)) } else { "Shared from your globe".to_string() };
            rows.push(row(connector, from, vec![probed(format!("connectors-shared-{ix}"), toggle)]));
        }
        card("Connectors", Some("Keys stay in your shell or the agent's sign-in, never in a folder.".into()), None, theme).child(if rows.is_empty() {
            quiet("No connectors yet. Add MCP server adds one; your globe's connectors show here too.", theme)
        } else {
            let rule = theme.border;
            div()
                .flex()
                .flex_col()
                .children(rows.into_iter().enumerate().map(|(ix, row)| div().when(ix > 0, |this| this.border_t_1().border_color(rule)).child(row)))
                .into_any_element()
        })
    }


    /// Usage this month: each usable connector with a usage source, in its own unit, with a bar
    /// of used against used plus left, when it was read, and Refresh.
    fn usage_card(&self, company: &CompanyView, data: &ConnectorsData, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let now = loomfox_core::time::now_secs();
        let users = |id: &str| -> Vec<String> {
            company.profiles.iter().filter(|p| p.connectors.iter().any(|c| c == id)).map(|p| p.name.clone()).collect()
        };
        let mut rows = Vec::new();
        for (ix, (connector, source)) in data.metered.iter().enumerate() {
            let key = (data.company.clone(), connector.id.clone());
            let reading = self.co.usage_reading.contains(&key);
            let error = self.co.usage_errors.get(&key);
            // Only this month's reading counts; last month's is no use here.
            let usage = data.usage.get(&connector.id).filter(|u| u.period == loomfox_core::time::month_of(now));
            let figures = match usage {
                Some(u) => div()
                    .flex()
                    .items_baseline()
                    .gap_1()
                    .font_features(crate::tokens::fonts::numeric())
                    .text_sm()
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(amount(u.used)))
                    .child(div().text_color(theme.muted_foreground).child(match u.left {
                        Some(left) => format!("used · {} {} left", amount(left), u.unit),
                        None => format!("{} used", u.unit),
                    }))
                    .into_any_element(),
                None => div().text_sm().text_color(theme.muted_foreground).child(if reading { "Reading…" } else { "Not read yet" }).into_any_element(),
            };
            let bar = usage.and_then(share).map(|fraction| {
                div()
                    .ml(px(36.0))
                    .h(px(4.0))
                    .rounded_full()
                    .bg(brand::panel_raised())
                    .child(div().h_full().rounded_full().bg(brand::fox_orange()).w(gpui::relative(fraction)))
            });
            let checked = match (reading, usage) {
                (true, Some(_)) => "Reading…".to_string(),
                (_, Some(u)) => format!("Checked {}", loomfox_core::time::ago(u.checked, now)),
                _ => String::new(),
            };
            let id = connector.id.clone();
            let source = *source;
            let refresh = probed(
                format!("usage-refresh-{ix}"),
                div()
                    .id(("usage-refresh", ix))
                    .text_color(brand::apricot())
                    .when(!reading, |this| {
                        this.cursor_pointer().hover(|style| style.text_color(brand::cream())).on_click(cx.listener(move |this, _, _, cx| {
                            this.refresh_usage(id.clone(), source, cx);
                        }))
                    })
                    .when(reading, |this| this.opacity(0.5))
                    .child("Refresh"),
            );
            let who = users(&connector.id);
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(crate::shell::atoms::logos::connector_logo(connector, 28.0))
                            .child(div().flex_none().text_sm().font_weight(FontWeight::SEMIBOLD).child(connector.name.clone()))
                            .child(div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(who.join(", ")))
                            .child(div().ml_auto().flex_none().child(figures)),
                    )
                    .children(bar)
                    .child(
                        div()
                            .ml(px(36.0))
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .when(!checked.is_empty(), |this| this.child(checked).child("·"))
                            .child(refresh),
                    )
                    .children(error.map(|error| div().ml(px(36.0)).text_xs().text_color(theme.destructive).child(error.clone())))
                    .into_any_element(),
            );
        }
        card("Usage this month", Some("Each connected service, in its own unit. Model tokens are on Spend.".into()), None, theme).child(if rows.is_empty() {
            let reporting: Vec<String> = loomfox_core::connector_usage::Source::ALL.iter().map(|source| source.label().to_string()).collect();
            quiet(&format!("None of these connectors reports its usage. Connectors that do: {}.", crate::shell::templates::companies::and_list(&reporting)), theme)
        } else {
            div().flex().flex_col().gap_4().children(rows).into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_group_and_the_bar_is_used_of_the_whole() {
        assert_eq!((amount(1240.0), amount(742.5), amount(5.63), amount(2932.91), amount(0.0)), ("1,240".into(), "742.5".into(), "5.63".into(), "2,932.91".into(), "0".into()));
        let usage = |used, left| Usage { used, left, unit: "credits".into(), period: "2026-12".into(), checked: 0 };
        assert_eq!(share(&usage(25.0, Some(75.0))), Some(0.25));
        assert_eq!(share(&usage(25.0, None)), None);
        assert_eq!(share(&usage(0.0, Some(0.0))), None);
    }
}
