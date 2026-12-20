//! Companies › Spend: one month of the company's spend. The header has a month picker (the
//! months with a usage file), Export CSV (the month file as CSV) and Budgets (the company budget
//! dialog). Below: the banners of bots stopped at their budget, four tiles (This month, At this
//! pace, Today, Tokens), the daily spend chart with the even-pace line, a row per bot with its
//! budget bar, runs and state, then By project, By model and Most expensive runs. Everything
//! comes from [`loomfox_core::usage::month_report`]: this month's is read with the rest of the
//! company, another month's off the UI thread when it is picked.

use std::path::PathBuf;

use gpui::{AnyElement, Context, Div, FontWeight, Hsla, div, hsla, prelude::*, px, relative};
use loomfox_core::usage::{self, MonthReport};

use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::molecules::foxes::{LinkLook, fox_badge, you_avatar};
use crate::shell::pages::onboarding::{chalk_button, probed};
use crate::shell::templates::companies::{
    Page, WorkerState, error_line, limit_usd, month_name, page_scroll, plural, probed_wide, quiet, status_label,
    worker_state,
};
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::Side;

/// The chart's bars at their tallest.
const PLOT: f32 = 150.0;
/// Rows a share card lists before the rest become "Other".
const SHARE_ROWS: usize = 4;
/// Most expensive runs listed.
const TOP_RUNS: usize = 5;

/// "$184.20": the page shows cents, as a bill does.
fn cents(usd: f64) -> String {
    format!("${:.2}", usd + 0.0)
}

/// "41.2M", "870K", "950".
fn tokens_short(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.0}K", n as f64 / 1_000.0),
        1_000_000..1_000_000_000 => format!("{:.1}M", n as f64 / 1_000_000.0),
        _ => format!("{:.1}B", n as f64 / 1_000_000_000.0),
    }
}

/// The month's dollars if the rest of it costs what the days so far did on average.
fn at_pace(spent: f64, day: u32, days: u32) -> f64 {
    if day == 0 { spent } else { spent / f64::from(day) * f64::from(days) }
}

/// "Dec 1–11".
fn day_range(month: &str, last: u32) -> String {
    let short: String = month_name(month).chars().take(3).collect();
    if last <= 1 { format!("{short} 1") } else { format!("{short} 1–{last}") }
}

/// A bar's label: "$12", "<$1" for cents, nothing for a day with no spend.
fn bar_label(usd: f64) -> String {
    match usd {
        usd if usd <= 0.0 => String::new(),
        usd if usd < 0.5 => "<$1".into(),
        usd => format!("${usd:.0}"),
    }
}

/// The first rows as they are, the rest added up as "Other".
fn shares(rows: &[(String, f64)]) -> Vec<(String, f64)> {
    let rows: Vec<(String, f64)> = rows.iter().filter(|(_, usd)| *usd > 0.0).cloned().collect();
    if rows.len() <= SHARE_ROWS + 1 {
        return rows;
    }
    let other: f64 = rows[SHARE_ROWS..].iter().map(|(_, usd)| usd).sum();
    let mut out = rows[..SHARE_ROWS].to_vec();
    out.push(("Other".into(), other));
    out
}

/// The share cards' colors, lightest first.
fn share_color(ix: usize) -> Hsla {
    const LIGHTNESS: [f32; 5] = [0.92, 0.62, 0.42, 0.3, 0.22];
    hsla(30.0 / 360.0, 0.04, LIGHTNESS[ix.min(LIGHTNESS.len() - 1)], 1.0)
}

fn chalk() -> Hsla {
    hsla(30.0 / 360.0, 0.04, 0.82, 1.0)
}

/// A thin bar `pct` full (clamped to 100).
fn meter(pct: f64, color: Hsla, theme: &Theme) -> Div {
    div()
        .w_full()
        .h(px(5.0))
        .rounded_full()
        .bg(theme.border)
        .overflow_hidden()
        .child(div().h_full().rounded_full().bg(color).w(relative((pct / 100.0).clamp(0.0, 1.0) as f32)))
}

fn panel(theme: &Theme) -> Div {
    div().flex().flex_col().rounded(px(12.0)).border_1().border_color(theme.border).bg(brand::panel_raised())
}

impl Shell {
    pub(in crate::shell) fn spend_page(
        &self,
        company: &CompanyView,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let home = &company.home;
        let picked = self.co.spend_month.as_ref().filter(|(path, ..)| *path == company.path);
        let (month, report) = match picked {
            Some((_, month, report)) => (month.clone(), report.as_ref()),
            None => (home.month.clone(), Some(&home.spend_report)),
        };
        let current = month == home.month;
        let subtitle = format!(
            "{} · {} {}{}",
            company.name,
            month_name(&month),
            month.get(..4).unwrap_or_default(),
            if current { " · resets on the 1st" } else { "" }
        );
        let header = div()
            .flex()
            .items_start()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_size(px(28.0)).font_weight(FontWeight::SEMIBOLD).child("Spend"))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(subtitle)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.spend_month_picker(company, &month, theme, cx))
                    .child(probed(
                        "spend-export",
                        Button::new("spend-export", "Export CSV")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .on_click(cx.listener({
                                let month = month.clone();
                                move |this, _, _, cx| this.export_spend(month.clone(), cx)
                            })),
                    ))
                    .child(probed(
                        "spend-budgets",
                        chalk_button(
                            "spend-budgets",
                            "Budgets",
                            cx.listener(|this, _, window, cx| this.open_company_settings(window, cx)),
                        )
                        .h(px(32.0))
                        .px_4()
                        .text_sm(),
                    )),
            );
        let mut page = div().flex().flex_col().gap_4().max_w(px(1280.0)).child(header);
        if let Some(error) = self.co.error.clone() {
            page = page.child(error_line(error, theme));
        }
        if let Some(saved) = &self.co.spend_saved {
            page = page.child(div().text_sm().text_color(theme.muted_foreground).child(format!("Saved {saved}.")));
        }
        let Some(report) = report else {
            return page_scroll("spend-scroll", page.child(quiet(&format!("Reading {}…", month_name(&month)), theme)));
        };
        if company.profiles.is_empty() && report.runs == 0 {
            return page_scroll(
                "spend-scroll",
                page.child(self.hire_line(
                    "spend",
                    "No spend yet",
                    "A bot's spend and budget show here once it runs.",
                    theme,
                    cx,
                )),
            );
        }
        let states: Vec<(&FoxView, WorkerState)> =
            company.profiles.iter().map(|fox| (fox, worker_state(fox, home))).collect();
        if current {
            let banners: Vec<AnyElement> = states
                .iter()
                .filter(|(fox, state)| {
                    matches!(state, WorkerState::OverBudget | WorkerState::Paused) && !fox.kept_paused
                })
                .enumerate()
                .map(|(ix, (fox, _))| self.pause_banner(ix, fox, theme, cx))
                .collect();
            page = page.children(banners);
        }
        let days = report.by_day.len() as u32;
        let today = if current { usage::day_of(loomfox_core::time::now_secs()).min(days) } else { days };
        let limits: f64 = company.profiles.iter().filter_map(limit_usd).sum();
        let budget = home.budget.map(|budget| budget.monthly_usd).or((limits > 0.0).then_some(limits));
        let working =
            states.iter().filter(|(_, state)| matches!(state, WorkerState::Working | WorkerState::Browsing)).count();
        page = page
            .child(self.spend_tiles(report, current, today, budget, working, theme))
            .child(
                // The breakdowns go under the chart and table when the two don't fit side by side.
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(560.0))
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(daily_chart(report, current, today, budget, theme))
                            .child(self.bot_table(report, &states, current, theme, cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(300.0))
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(share_card(
                                "By project",
                                "spend-projects",
                                &project_rows(report, |id| {
                                    company.projects.iter().find(|project| project.id == id).map(|project| project.name.clone())
                                }),
                                "No project spend this month.",
                                theme,
                            ))
                            .child(share_card("By model", "spend-models", &report.by_model, "No priced model this month.", theme))
                            .child(top_runs(self, company, report, theme, cx)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Costs come from the tokens each agent reports, at your provider's API rates. Plan usage (your Claude or Codex subscription) is separate."),
            );
        page_scroll("spend-scroll", page)
    }

    fn spend_month_picker(
        &self,
        company: &CompanyView,
        month: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut months = company.home.spend_months.clone();
        if !months.contains(&company.home.month) {
            months.insert(0, company.home.month.clone());
        }
        let chip = div()
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(32.0))
            .px_3()
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_sm()
            .cursor_pointer()
            .hover(|this| this.border_color(theme.ring))
            .child(month_name(month))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut menu = DropdownMenu::new("spend-month-menu", self.co.spend_month_open)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("spend-month", chip))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.co.spend_month_open = *open;
                cx.notify();
            }));
        for each in months {
            let label = format!("{} {}", month_name(&each), each.get(..4).unwrap_or_default());
            menu = menu.item(
                MenuItem::new(label)
                    .checked(each == month)
                    .on_select(cx.listener(move |this, _, _, cx| this.pick_spend_month(each.clone(), cx))),
            );
        }
        menu.into_any_element()
    }

    /// Shows `month` on Spend: this month's report is already read; another's is read off the
    /// UI thread.
    fn pick_spend_month(&mut self, month: String, cx: &mut Context<Self>) {
        self.co.spend_month_open = false;
        self.co.spend_saved = None;
        let Some(company) = self.current_company() else { return };
        if month == company.home.month {
            self.co.spend_month = None;
            cx.notify();
            return;
        }
        let path = company.path.clone();
        self.co.spend_month = Some((path.clone(), month.clone(), None));
        cx.notify();
        let read = cx.background_spawn({
            let path = path.clone();
            let month = month.clone();
            async move { usage::month_report(&path, &month, &usage::spend_sessions(&path)) }
        });
        cx.spawn(async move |this, cx| {
            let report = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some((shown, shown_month, slot)) = &mut this.co.spend_month
                    && *shown == path
                    && *shown_month == month
                {
                    *slot = Some(report);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Export CSV: asks where, then writes the month's lines there.
    fn export_spend(&mut self, month: String, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let folder =
            path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_else(|| "company".into());
        let name = format!("{folder}-spend-{month}.csv");
        let start = loomfox_core::platform::home()
            .filter(|home| !home.is_empty())
            .map(|home| PathBuf::from(home).join("Downloads"))
            .filter(|downloads| downloads.is_dir())
            .unwrap_or_else(|| path.clone());
        self.co.spend_saved = None;
        self.co.error = None;
        let asked = cx.prompt_for_new_path(&start, Some(&name));
        cx.spawn(async move |this, cx| {
            let target = match asked.await {
                Ok(Ok(Some(target))) => target,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.co.error = Some(format!("Couldn't open the save panel: {error}"));
                        cx.notify();
                    });
                    return;
                }
            };
            let written = cx
                .background_spawn({
                    let target = target.clone();
                    async move { std::fs::write(&target, usage::month_csv(&path, &month)) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match written {
                    Ok(()) => this.co.spend_saved = Some(target.display().to_string()),
                    Err(error) => this.co.error = Some(format!("Couldn't save the CSV: {error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn spend_tiles(
        &self,
        report: &MonthReport,
        current: bool,
        today: u32,
        budget: Option<f64>,
        working: usize,
        theme: &Theme,
    ) -> AnyElement {
        let days = report.by_day.len() as u32;
        let tile = |ix: usize, label: String, value: Div, under: AnyElement| {
            probed(
                format!("spend-tile-{ix}"),
                div()
                    .size_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .px_4()
                    .py(px(14.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .child(div().text_sm().text_color(theme.muted_foreground).child(label))
                    .child(value)
                    .child(under),
            )
        };
        let big = |text: String| {
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap_x(px(6.0))
                .child(div().text_size(px(26.0)).font_weight(FontWeight::SEMIBOLD).child(text))
        };
        let small = |text: String| div().text_xs().text_color(theme.muted_foreground).child(text).into_any_element();
        let month_label = if current { "this month".to_string() } else { format!("in {}", month_name(&report.month)) };

        let this_month = {
            let value = big(cents(report.usd));
            match budget {
                Some(budget) => {
                    let pct = report.usd / budget * 100.0;
                    let color = if pct >= 100.0 { brand::fox_orange() } else { chalk() };
                    tile(
                        0,
                        if current { "This month".into() } else { month_name(&report.month).to_string() },
                        value.child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(format!("of {}", cents(budget).trim_end_matches(".00"))),
                        ),
                        div().pt_1().child(meter(pct, color, theme)).into_any_element(),
                    )
                }
                None => tile(
                    0,
                    if current { "This month".into() } else { month_name(&report.month).to_string() },
                    value,
                    small("No company budget".into()),
                ),
            }
        };
        let pace = if current {
            let projected = at_pace(report.usd, today, days);
            let over = budget.filter(|budget| projected > *budget);
            let by = format!("by {} {days}", month_name(&report.month).chars().take(3).collect::<String>());
            let line = match budget {
                Some(budget) if projected > budget => {
                    format!("{by} · {} over budget", cents(projected - budget).trim_end_matches(".00"))
                }
                Some(budget) => format!("{by} · {} under budget", cents(budget - projected).trim_end_matches(".00")),
                None => by,
            };
            tile(
                1,
                "At this pace".into(),
                div()
                    .text_size(px(26.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(over.is_some(), |this| this.text_color(brand::fox_orange()))
                    .child(format!("${projected:.0}")),
                small(line),
            )
        } else {
            tile(
                1,
                "Daily average".into(),
                big(cents(report.usd / f64::from(days.max(1)))),
                small(format!("over {days} days")),
            )
        };
        let day = if current {
            let spent = report.by_day.get(today.saturating_sub(1) as usize).copied().unwrap_or(0.0);
            let line = match working {
                0 => "No bot working now".to_string(),
                n => format!("{} working now", plural(n, "bot", "bots")),
            };
            tile(2, "Today".into(), big(cents(spent)), small(line))
        } else {
            let busiest =
                report.by_day.iter().enumerate().filter(|(_, usd)| **usd > 0.0).max_by(|a, b| a.1.total_cmp(b.1));
            match busiest {
                Some((ix, usd)) => tile(
                    2,
                    "Busiest day".into(),
                    big(cents(*usd)),
                    small(day_range(&report.month, 1).replace(" 1", &format!(" {}", ix + 1))),
                ),
                None => tile(2, "Busiest day".into(), big(cents(0.0)), small("No spend".into())),
            }
        };
        let cached = if report.tokens == 0 {
            0
        } else {
            (report.cache_read as f64 / report.tokens as f64 * 100.0).round() as u64
        };
        let tokens = tile(
            3,
            format!("Tokens {month_label}"),
            big(tokens_short(report.tokens)),
            small(format!("{} · {cached}% from cache", plural(report.runs, "run", "runs"))),
        );
        div()
            .flex()
            .gap_4()
            .children([this_month, pace, day, tokens].map(|tile| div().flex_1().min_w_0().child(tile)))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn bot_table(
        &self,
        report: &MonthReport,
        states: &[(&FoxView, WorkerState)],
        current: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cell = |width: f32| div().flex_none().w(px(width));
        let head = |text: &'static str| div().text_xs().text_color(theme.muted_foreground).child(text);
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2p5()
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1().min_w_0().child(head("Bot")))
            .child(cell(84.0).flex().justify_end().child(head(if current { "This month" } else { "Spent" })))
            .child(cell(150.0).child(head("Of its budget")))
            .child(cell(44.0).flex().justify_end().child(head("Runs")))
            .when(current, |this| this.child(cell(150.0).child(head("State"))));
        let mut bots: Vec<(&FoxView, WorkerState, usage::FoxMonth)> = states
            .iter()
            .map(|(fox, state)| (*fox, *state, report.by_fox.get(&fox.id).cloned().unwrap_or_default()))
            .collect();
        bots.sort_by(|a, b| b.2.usd.total_cmp(&a.2.usd).then_with(|| a.0.name.cmp(&b.0.name)));
        let name_cell = |badge: AnyElement, name: &str, role: Option<&str>| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2p5()
                .child(badge)
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(name.to_string()))
                .children(role.map(|role| {
                    div().min_w_0().truncate().text_sm().text_color(theme.muted_foreground).child(role.to_string())
                }))
        };
        // Dollars, with the month's model tokens under them.
        let money_cell = |usd: String, tokens: u64| {
            cell(84.0)
                .flex()
                .flex_col()
                .items_end()
                .font_features(crate::tokens::fonts::numeric())
                .child(div().text_sm().child(usd))
                .child(div().text_xs().text_color(theme.muted_foreground).child(format!("{} tok", tokens_short(tokens))))
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        for (ix, (fox, state, spent)) in bots.into_iter().enumerate() {
            let budget = match (limit_usd(fox), fox.budget) {
                (Some(limit), Some(settings)) => {
                    let pct = spent.usd / limit * 100.0;
                    let color = if pct >= 100.0 {
                        brand::fox_orange()
                    } else if pct >= settings.soft_pct as f64 {
                        brand::apricot()
                    } else {
                        chalk()
                    };
                    div().flex().flex_col().gap_1().child(meter(pct, color, theme)).child(
                        div().text_xs().text_color(theme.muted_foreground).child(format!(
                            "{}% of {}",
                            pct.round() as u64,
                            cents(limit).trim_end_matches(".00")
                        )),
                    )
                }
                _ => div().text_xs().text_color(theme.muted_foreground).child("no budget"),
            };
            let role = fox
                .role
                .as_deref()
                .filter(|role| !role.is_empty())
                .map(crate::shell::organisms::workflow_chat::role_label);
            // The task-state token's pill: the quiet states (Paused, Idle) keep a plain border.
            let border = if matches!(state, WorkerState::Paused | WorkerState::Idle) { theme.border } else { state.color(theme).opacity(0.45) };
            let id = fox.id.clone();
            rows.push(probed_wide(
                format!("spend-row-{ix}"),
                div()
                    .id(("spend-row", ix))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2p5()
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .child(name_cell(fox_badge(&fox.name, fox.portrait.as_ref(), 24.0), &fox.name, role.as_deref()))
                    .child(money_cell(cents(spent.usd), spent.tokens))
                    .child(cell(150.0).child(budget))
                    .child(
                        cell(44.0)
                            .flex()
                            .justify_end()
                            .font_features(crate::tokens::fonts::numeric())
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(spent.runs.to_string()),
                    )
                    .when(current, |this| {
                        this.child(
                            cell(150.0).child(
                                div().flex().child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(border)
                                        .child(status_label(state, format!("spend-state-{ix}"), theme, cx)),
                                ),
                            ),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Budget;
                        this.go(Page::Worker(id.clone()), cx)
                    })),
            ));
        }
        let mut removed: Vec<(&String, &usage::FoxMonth)> =
            report.by_fox.iter().filter(|(id, _)| !states.iter().any(|(fox, _)| &fox.id == *id)).collect();
        removed.sort_by(|a, b| b.1.usd.total_cmp(&a.1.usd).then_with(|| a.0.cmp(b.0)));
        for (id, spent) in removed {
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2p5()
                    .child(name_cell(fox_badge(id, None, 24.0), id, Some("removed")))
                    .child(money_cell(cents(spent.usd), spent.tokens))
                    .child(cell(150.0))
                    .child(
                        cell(44.0)
                            .flex()
                            .justify_end()
                            .font_features(crate::tokens::fonts::numeric())
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(spent.runs.to_string()),
                    )
                    .when(current, |this| this.child(cell(150.0)))
                    .into_any_element(),
            );
        }
        if report.yours.runs > 0 {
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2p5()
                    .child(name_cell(you_avatar(24.0, theme), "You", Some("your own sessions")))
                    .child(money_cell(cents(report.yours.usd), report.yours.tokens))
                    .child(cell(150.0).child(div().text_xs().text_color(theme.muted_foreground).child("no budget")))
                    .child(
                        cell(44.0)
                            .flex()
                            .justify_end()
                            .font_features(crate::tokens::fonts::numeric())
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(report.yours.runs.to_string()),
                    )
                    .when(current, |this| this.child(cell(150.0)))
                    .into_any_element(),
            );
        }
        let last = rows.len().saturating_sub(1);
        panel(theme)
            .overflow_hidden()
            .child(header)
            .children(
                rows.into_iter().enumerate().map(|(ix, row)| {
                    div().when(ix < last, |this| this.border_b_1().border_color(theme.border)).child(row)
                }),
            )
            .into_any_element()
    }
}

fn daily_chart(
    report: &MonthReport,
    current: bool,
    today: u32,
    budget: Option<f64>,
    theme: &Theme,
) -> AnyElement {
    let days = report.by_day.len() as u32;
    let shown = &report.by_day[..(today as usize).min(report.by_day.len())];
    let pace = budget.map(|budget| budget / f64::from(days.max(1)));
    let top = shown.iter().copied().fold(0.0, f64::max).max(pace.unwrap_or(0.0)).max(0.01) * 1.1;
    let height = |usd: f64| (usd / top) as f32 * PLOT;
    let header = div()
        .flex()
        .items_baseline()
        .gap_2()
        .child(div().font_weight(FontWeight::SEMIBOLD).child("Daily spend"))
        .children(budget.map(|budget| {
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("dashed line: even pace to stay under {}", cents(budget).trim_end_matches(".00")))
        }))
        .child(div().flex_1())
        .child(
            div()
                .flex_none()
                .text_xs()
                .font_features(crate::tokens::fonts::numeric())
                .text_color(theme.muted_foreground)
                .child(day_range(&report.month, today)),
        );
    let mut card = panel(theme).gap_3().px_4().py_3p5().child(header);
    if shown.iter().all(|usd| *usd <= 0.0) {
        card = card.child(
            div()
                .h(px(PLOT))
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(format!("No spend in {} yet.", month_name(&report.month))),
        );
    } else {
        let label = |text: String| {
            div().text_size(px(10.0)).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(text)
        };
        let gap = if shown.len() > 16 { px(3.0) } else { px(10.0) };
        let columns = shown.iter().enumerate().map(|(ix, usd)| {
            let is_today = current && ix + 1 == today as usize;
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .justify_end()
                .items_center()
                .gap_1()
                .child(label(bar_label(*usd)).when(is_today, |this| this.text_color(brand::fox_orange())))
                .child(
                    div()
                        .w_full()
                        .max_w(px(40.0))
                        .h(px(height(*usd).max(if *usd > 0.0 { 2.0 } else { 0.0 })))
                        .rounded_t(px(3.0))
                        .bg(if is_today { brand::fox_orange() } else { chalk() }),
                )
        });
        let pace_line = pace.map(|pace| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(height(pace)))
                .h(px(1.0))
                .flex()
                .gap(px(4.0))
                .overflow_hidden()
                .children(
                    (0..240).map(|_| div().flex_none().w(px(4.0)).h(px(1.0)).bg(brand::fox_orange().opacity(0.75))),
                )
        });
        let days_row = div().flex().gap(gap).children(
            shown
                .iter()
                .enumerate()
                .map(|(ix, _)| div().flex_1().min_w_0().flex().justify_center().child(label((ix + 1).to_string()))),
        );
        card = card
            .child(
                div().relative().h(px(PLOT + 18.0)).flex().items_end().gap(gap).children(columns).children(pace_line),
            )
            .child(days_row);
    }
    if report.undated > 0.0 {
        card = card.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("{} isn't drawn: it was recorded before usage named its day.", cents(report.undated))),
        );
    }
    card.into_any_element()
}

/// By project's rows: each project, and the runs outside any (channels, DMs) as one more, most
/// first, so they add up to the month.
fn project_rows(report: &MonthReport, name: impl Fn(&str) -> Option<String>) -> Vec<(String, f64)> {
    let mut rows: Vec<(String, f64)> =
        report.by_project.iter().map(|(id, usd)| (name(id).unwrap_or_else(|| id.clone()), *usd)).collect();
    if report.no_project > 0.0 {
        rows.push((NO_PROJECT.to_string(), report.no_project));
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    rows
}

/// By project's row for runs in no project: a channel's own folder, your DMs.
const NO_PROJECT: &str = "No project";

/// A run's line in Most expensive runs: its task when it had one, else where it ran ("#studio
/// reply", "DM with Sage"), else its agent and project.
fn run_title(run: &usage::RunSpend, project: impl Fn(&str) -> String, bot: impl Fn(&str) -> String) -> String {
    let agent = usage::agent_words(&run.agent);
    match (&run.task, &run.title, &run.place) {
        (Some(_), Some(title), _) => match &run.task_id {
            Some(id) => format!("{id} {title}"),
            None => title.clone(),
        },
        (Some(key), None, _) => format!("Task {key}"),
        (None, _, Some(usage::RunPlace::Channel(channel))) => format!("#{channel} reply"),
        (None, _, Some(usage::RunPlace::Direct(id))) => format!("DM with {}", bot(id)),
        (None, ..) if run.project.is_empty() => format!("A {agent} run"),
        (None, ..) => format!("A {agent} run in {}", project(&run.project)),
    }
}

fn share_card(
    title: &'static str,
    probe: &'static str,
    rows: &[(String, f64)],
    empty: &'static str,
    theme: &Theme,
) -> AnyElement {
    let rows = shares(rows);
    let total: f64 = rows.iter().map(|(_, usd)| usd).sum();
    let mut card = panel(theme).gap_3().px_4().py_3p5().child(div().font_weight(FontWeight::SEMIBOLD).child(title));
    if rows.is_empty() || total <= 0.0 {
        card = card.child(div().text_sm().text_color(theme.muted_foreground).child(empty));
    } else {
        card = card
            .child(div().flex().gap(px(2.0)).h(px(6.0)).rounded_full().overflow_hidden().children(
                rows.iter().enumerate().map(|(ix, (_, usd))| {
                    div().h_full().flex_basis(px(0.0)).flex_grow((usd / total) as f32).bg(share_color(ix))
                }),
            ))
            .children(rows.iter().enumerate().map(|(ix, (name, usd))| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(div().flex_none().size(px(8.0)).rounded(px(2.0)).bg(share_color(ix)))
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(div().flex_none().font_features(crate::tokens::fonts::numeric()).child(cents(*usd)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(36.0))
                            .flex()
                            .justify_end()
                            .font_features(crate::tokens::fonts::numeric())
                            .text_color(theme.muted_foreground)
                            .child(format!("{}%", (usd / total * 100.0).round() as u64)),
                    )
            }));
    }
    probed(probe, card.w_full()).into_any_element()
}

fn top_runs(shell: &Shell, company: &CompanyView, report: &MonthReport, theme: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let project_name = |id: &str| {
        company
            .projects
            .iter()
            .find(|project| project.id == id)
            .map(|project| project.name.clone())
            .unwrap_or_else(|| id.to_string())
    };
    let rows: Vec<AnyElement> = report
        .top_runs
        .iter()
        .filter(|run| run.usd > 0.0)
        .take(TOP_RUNS)
        .enumerate()
        .map(|(ix, run)| {
            let badge = match run.fox.as_deref() {
                Some(id) => match company.profile(id) {
                    Some(fox) => {
                        shell.bot_link(format!("spend-run-face-{ix}"), id, LinkLook::Face, fox_badge(&fox.name, fox.portrait.as_ref(), 20.0), cx)
                    },
                    None => fox_badge(id, None, 20.0),
                },
                None => you_avatar(20.0, theme),
            };
            let title = run_title(run, project_name, |id| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string()));
            let outcome = run.outcome.clone().filter(|outcome| outcome != "completed");
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(badge)
                .child(div().flex_1().min_w_0().flex().flex_col().child(div().truncate().child(title)).children(
                    outcome.map(|outcome| {
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(outcome)
                    }),
                ))
                .child(div().flex_none().font_features(crate::tokens::fonts::numeric()).child(cents(run.usd)))
                .into_any_element()
        })
        .collect();
    let empty = rows.is_empty();
    probed(
        "spend-runs",
        panel(theme)
            .w_full()
            .gap_3()
            .px_4()
            .py_3p5()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Most expensive runs"))
            .when(empty, |this| {
                this.child(div().text_sm().text_color(theme.muted_foreground).child("No priced runs this month."))
            })
            .children(rows),
    )
}

#[cfg(test)]
mod tests {
    use super::{NO_PROJECT, at_pace, bar_label, cents, day_range, project_rows, run_title, shares, tokens_short};
    use loomfox_core::usage::{MonthReport, RunPlace, RunSpend};

    #[test]
    fn by_project_counts_runs_outside_a_project_so_it_adds_up() {
        let report = MonthReport {
            usd: 1.8,
            by_project: vec![("fieldnote-site".into(), 0.71)],
            no_project: 1.09,
            ..MonthReport::default()
        };
        let rows = project_rows(&report, |id| (id == "fieldnote-site").then(|| "Fieldnote site".to_string()));
        assert_eq!(rows, vec![(NO_PROJECT.to_string(), 1.09), ("Fieldnote site".to_string(), 0.71)]);
        assert!((rows.iter().map(|(_, usd)| usd).sum::<f64>() - report.usd).abs() < 1e-9);
        let only = MonthReport { by_project: vec![("a".into(), 2.0)], ..MonthReport::default() };
        assert_eq!(project_rows(&only, |_| None), vec![("a".to_string(), 2.0)], "no row for nothing");
    }

    #[test]
    fn a_run_without_a_task_is_named_by_where_it_ran() {
        let project = |id: &str| format!("P {id}");
        let bot = |id: &str| if id == "sage" { "Sage".to_string() } else { id.to_string() };
        let run = |place: Option<RunPlace>, project: &str| RunSpend { agent: "claude".into(), project: project.into(), place, ..RunSpend::default() };
        assert_eq!(run_title(&run(Some(RunPlace::Channel("studio".into())), ""), project, bot), "#studio reply");
        assert_eq!(run_title(&run(Some(RunPlace::Direct("sage".into())), ""), project, bot), "DM with Sage");
        assert_eq!(run_title(&run(Some(RunPlace::Project), "site"), project, bot), "A Claude Code run in P site");
        assert_eq!(run_title(&run(None, ""), project, bot), "A Claude Code run");
        let task = RunSpend { task: Some("9".into()), task_id: Some("KIT-9".into()), title: Some("Thumbnails".into()), ..run(Some(RunPlace::Channel("studio".into())), "") };
        assert_eq!(run_title(&task, project, bot), "KIT-9 Thumbnails", "a task names it first");
    }

    #[test]
    fn the_page_says_its_numbers_short() {
        assert_eq!(cents(184.2), "$184.20");
        assert_eq!(cents(-0.0), "$0.00");
        assert_eq!(tokens_short(950), "950");
        assert_eq!(tokens_short(870_400), "870K");
        assert_eq!(tokens_short(41_200_000), "41.2M");
        assert_eq!(bar_label(0.0), "");
        assert_eq!(bar_label(0.2), "<$1");
        assert_eq!(bar_label(12.4), "$12");
        assert_eq!(day_range("2026-12", 11), "Dec 1–11");
        assert_eq!(day_range("2026-11", 1), "Nov 1");
    }

    #[test]
    fn the_pace_spreads_the_days_so_far_over_the_month() {
        assert_eq!(at_pace(184.2, 11, 31).round(), 519.0);
        assert_eq!(at_pace(10.0, 0, 31), 10.0);
    }

    #[test]
    fn share_cards_list_four_and_add_up_the_rest() {
        let rows: Vec<(String, f64)> =
            (1..=7).map(|n| (format!("p{n}"), 10.0 - n as f64)).chain([("none".to_string(), 0.0)]).collect();
        let shown = shares(&rows);
        assert_eq!(shown.len(), 5);
        assert_eq!(shown[4], ("Other".to_string(), 5.0 + 4.0 + 3.0));
        assert_eq!(shares(&rows[..5]).len(), 5, "five fit without an Other");
    }
}
