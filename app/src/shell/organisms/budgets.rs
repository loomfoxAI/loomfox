//! Code mode's footer and its bot budgets sheet: each agent plan's meter, the company's spend
//! this month against its budget, the bots that need a look (paused, or past their budget's
//! alert), and "All N bots", which opens every bot's budget with a Raise for those that need it.

use gpui::{AnyElement, Context, Div, Entity, FontWeight, Hsla, div, prelude::*, px, rgb};

use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::molecules::foxes::fox_avatar;
use crate::shell::templates::companies::{budget_raise, dollars, over_budget};
use crate::tokens::{brand, fonts};
use crate::tokens::icons::{CHEVRON_DOWN, icon};
use crate::tokens::theme::Theme;
use crate::ui::input::TextInput;
use crate::ui::popover::{Align, Popover, Side};

pub(in crate::shell) struct BudgetsUi {
    pub open: bool,
    /// Sorted by name, else by the share of budget used.
    pub by_name: bool,
    pub query: Entity<TextInput>,
    /// In Code mode, the bot whose row was clicked: its row says where to change its budget.
    pub picked: Option<String>,
}

impl BudgetsUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let query = cx.new(|cx| TextInput::new(cx).placeholder(t!("budgets.find_bot")));
        cx.observe(&query, |_, _, cx| cx.notify()).detach();
        Self { open: false, by_name: false, query, picked: None }
    }
}

/// One bot's line in the footer and the sheet.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct BotBudget {
    pub id: String,
    pub name: String,
    /// Dollars this month, and the monthly limit (None: no budget set).
    pub used: f64,
    pub limit: Option<f64>,
    /// The share used, 0–100+, when it has a limit.
    pub percent: Option<u64>,
    /// At or past its alert, or stopped at its limit.
    pub warns: bool,
    pub paused: bool,
    /// Its live agent sessions.
    pub live: usize,
}

impl BotBudget {
    /// Paused, or at its budget's alert: the footer names it.
    pub fn needs_look(&self) -> bool {
        self.paused || self.warns
    }

    /// Under the name: paused, its live sessions, or idle.
    pub fn status(&self) -> String {
        match (self.paused, self.live) {
            (true, _) => t!("budgets.paused_word").into(),
            (false, 0) => t!("budgets.idle_word").into(),
            (false, n) => crate::i18n::count(n, "budgets.sessions_live"),
        }
    }
}

pub(in crate::shell) fn bot_budget(fox: &FoxView, company: &CompanyView) -> BotBudget {
    let used = company.home.spend_by_fox.get(&fox.id).copied().unwrap_or(0.0);
    let budget = fox.budget.filter(|budget| budget.limit > 0);
    let live = company.home.runs.iter().filter(|run| run.fox.as_deref() == Some(fox.id.as_str())).count();
    BotBudget {
        id: fox.id.clone(),
        name: fox.name.clone(),
        used,
        limit: budget.map(|budget| budget.limit as f64 / 100.0),
        percent: budget.map(|budget| budget.percent()),
        warns: budget.is_some_and(|budget| budget.warns()) || over_budget(fox),
        paused: fox.paused_reason.is_some(),
        live,
    }
}

/// The bots the footer names: paused first, then the most used.
pub(in crate::shell) fn needing_look(bots: &[BotBudget]) -> Vec<&BotBudget> {
    let mut out: Vec<&BotBudget> = bots.iter().filter(|bot| bot.needs_look()).collect();
    out.sort_by_key(|bot| (!bot.paused, std::cmp::Reverse(bot.percent.unwrap_or(0))));
    out
}

/// The sheet's order: by name, or the most used share first (bots with no budget last).
pub(in crate::shell) fn sorted(mut bots: Vec<BotBudget>, by_name: bool) -> Vec<BotBudget> {
    if by_name {
        bots.sort_by_key(|bot| bot.name.to_lowercase());
    } else {
        bots.sort_by(|a, b| {
            let share = |bot: &BotBudget| bot.percent.map_or(-1, |pct| pct as i64);
            share(b).cmp(&share(a)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
    }
    bots
}

/// A meter's fill: red at the limit, fox orange past the alert, apricot under it.
fn fill_color(bot: &BotBudget) -> Hsla {
    match bot.percent {
        Some(pct) if pct >= 100 => brand::failed(),
        _ if bot.warns => brand::fox_orange(),
        _ => brand::apricot(),
    }
}

/// A thin meter, `share` of it filled.
pub(in crate::shell) fn meter(width: f32, share: f32, color: Hsla) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .h(px(6.0))
        .rounded(px(3.0))
        .overflow_hidden()
        .bg(rgb(0x303032))
        .child(div().h_full().w(px(width * share.clamp(0.0, 1.0))).bg(color))
}

/// "$18 / $20", or "$18" with no limit.
fn amounts(bot: &BotBudget) -> String {
    match bot.limit {
        Some(limit) => format!("{} / {}", dollars(bot.used), dollars(limit)),
        None => dollars(bot.used),
    }
}

impl Shell {
    pub(in crate::shell) fn bot_budgets(&self) -> Vec<BotBudget> {
        let Some(company) = self.current_company() else { return Vec::new() };
        company.profiles.iter().filter(|fox| !fox.pending).map(|fox| bot_budget(fox, company)).collect()
    }

    /// The footer: plan meters, the company's month, the bots that need a look, All N bots.
    pub(in crate::shell) fn token_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let plans = self.plans_segment(theme, cx);
        let Some(company) = self.current_company() else { return div() };
        let bots = self.bot_budgets();
        let rule = || div().flex_none().w(px(1.0)).h(px(16.0)).bg(theme.border);
        // The company: this month's spend, against its budget when it has one.
        let limit = company.home.budget.as_ref().map(|budget| budget.monthly_usd).filter(|usd| *usd > 0.0);
        let spend = company.home.spend;
        let company_part = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(crate::shell::molecules::project_tile::company_tile(company, 18.0))
            .when_some(limit, |this, limit| this.child(meter(56.0, (spend / limit) as f32, brand::apricot())))
            .child(match limit {
                Some(limit) => t!("budgets.of_this_month", spent = dollars(spend), limit = dollars(limit)),
                None => t!("budgets.this_month", spent = dollars(spend)),
            });
        let looks: Vec<AnyElement> = needing_look(&bots)
            .into_iter()
            .take(3)
            .map(|bot| {
                let profile = company.profile(&bot.id);
                let face = fox_avatar(&bot.name, profile.and_then(|p| p.portrait.as_ref()), 18.0);
                let words = if bot.paused {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_color(brand::quiet())
                        .child(crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Paused, 12.0, format!("foot-paused-{}", bot.id), theme, cx))
                        .child(t!("budgets.bot_paused", name = bot.name))
                } else {
                    div()
                        .text_color(brand::fox_orange())
                        .child(format!("{} {}%", bot.name, bot.percent.unwrap_or(100)))
                };
                div().flex_none().flex().items_center().gap(px(6.0)).child(face).child(words).into_any_element()
            })
            .collect();
        let count = bots.len();
        div()
            .flex_none()
            .h(px(crate::shell::FOOTER))
            .flex()
            .items_center()
            .gap(px(18.0))
            .px_4()
            .font_features(fonts::numeric())
            .text_size(px(11.5))
            .text_color(theme.muted_foreground)
            .whitespace_nowrap()
            .overflow_hidden()
            .bg(brand::panel())
            .border_t_1()
            .border_color(theme.border)
            .child(plans)
            .child(rule())
            .child(company_part)
            .when(!looks.is_empty(), |this| this.child(rule()).child(t!("budgets.needs_a_look")).children(looks))
            .child(div().flex_1())
            .when(count > 0, |this| this.child(self.budgets_sheet(count, theme, cx)))
    }

    /// "All N bots", and the sheet it opens above the footer.
    fn budgets_sheet(&self, count: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.budgets.open;
        let trigger = div()
            .id("all-bots")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .text_color(theme.foreground)
            .cursor_pointer()
            .hover(|style| style.bg(brand::panel_raised()))
            .child(crate::i18n::count(count, "budgets.all_bots"))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        Popover::new("budgets", open)
            .side(Side::Top)
            .align(Align::End)
            .width(px(470.0))
            .padded(false)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.budgets.open = *open;
                cx.notify();
            }))
            .trigger(crate::shell::pages::onboarding::probed("all-bots", trigger))
            .when(open, |this| this.child(self.budgets_body(theme, cx)))
            .into_any_element()
    }

    fn budgets_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.current_company() else { return div().into_any_element() };
        let query = self.budgets.query.read(cx).text().to_lowercase();
        let all = self.bot_budgets();
        let total = all.len();
        let shown: Vec<BotBudget> = sorted(
            all.into_iter().filter(|bot| query.is_empty() || bot.name.to_lowercase().contains(&query)).collect(),
            self.budgets.by_name,
        );
        let (look, rest): (Vec<BotBudget>, Vec<BotBudget>) = shown.into_iter().partition(BotBudget::needs_look);
        let month = crate::shell::templates::companies::month_name(&company.home.month);
        // The company's budget, and how much of it no bot's budget takes.
        let limit = company.home.budget.as_ref().map(|budget| budget.monthly_usd).filter(|usd| *usd > 0.0);
        let assigned: f64 = company.profiles.iter().filter_map(crate::shell::templates::companies::limit_usd).sum();
        let spend = company.home.spend;
        let company_row = div()
            .flex()
            .items_center()
            .gap_3()
            .text_xs()
            .child(div().w(px(70.0)).text_color(theme.muted_foreground).child(t!("budgets.company")))
            .when_some(limit, |this, limit| this.child(meter(150.0, (spend / limit) as f32, brand::fox_orange())))
            .child(div().font_features(fonts::numeric()).text_color(theme.foreground).child(match limit {
                Some(limit) => format!("{} / {}", dollars(spend), dollars(limit)),
                None => dollars(spend),
            }))
            .child(div().flex_1())
            .when_some(limit.filter(|limit| *limit > assigned), |this, limit| {
                this.child(div().text_color(theme.muted_foreground).child(t!("budgets.unassigned", amount = dollars(limit - assigned))))
            });
        let segment = |label: gpui::SharedString, on: bool, by_name: bool, cx: &mut Context<Self>| {
            div()
                .id(label.clone())
                .flex_1()
                .flex()
                .justify_center()
                .py(px(6.0))
                .rounded(px(6.0))
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .when(on, |this| this.bg(brand::fox_orange()).text_color(rgb(0x1a1410)))
                .when(!on, |this| this.text_color(theme.foreground))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.budgets.by_name = by_name;
                    cx.notify();
                }))
                .child(label)
        };
        let by_name = self.budgets.by_name;
        let controls = div()
            .flex()
            .gap_2()
            .child(div().flex_1().child(self.budgets.query.clone()))
            .child(
                div()
                    .w(px(176.0))
                    .flex()
                    .p(px(3.0))
                    .gap(px(2.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .child(segment(t!("budgets.most_used").into(), !by_name, false, cx))
                    .child(segment(t!("budgets.by_name").into(), by_name, true, cx)),
            );
        let heading = |text: String| div().pt_2().text_sm().font_weight(FontWeight::MEDIUM).child(text);
        let mut list: Vec<AnyElement> = Vec::new();
        if !look.is_empty() {
            list.push(heading(t!("budgets.needs_a_look_count", count = look.len()).into()).into_any_element());
            list.extend(look.iter().map(|bot| self.budget_row(bot, true, theme, cx)));
        }
        if !rest.is_empty() {
            list.push(heading(t!("budgets.under_alert_count", count = rest.len()).into()).into_any_element());
            list.extend(rest.iter().map(|bot| self.budget_row(bot, false, theme, cx)));
        }
        if list.is_empty() {
            list.push(div().py_4().text_sm().text_color(theme.muted_foreground).child(t!("budgets.no_bot_by_name")).into_any_element());
        }
        // The footer is on one line; the sheet isn't.
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p(px(14.0))
            .text_size(px(14.0))
            .whitespace_normal()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_3()
                    .child(div().font_weight(FontWeight::BOLD).text_color(brand::done()).child(t!("budgets.title")))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(t!("budgets.month_this_month", month = month)))
                    .child(div().flex_1())
                    .child(div().text_xs().font_features(fonts::numeric()).text_color(theme.muted_foreground).child(t!("budgets.bots_total", count = total))),
            )
            .child(company_row)
            .child(controls)
            .child(
                crate::ui::scroll_area::ScrollArea::new("budgets-list")
                    .max_h(px(420.0))
                    .child(div().flex().flex_col().gap_1().children(list)),
            )
            .child(div().h(px(1.0)).bg(theme.border))
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                if self.mode == crate::shell::CODE_MODE {
                    t!("budgets.help_code")
                } else {
                    t!("budgets.help_companies")
                },
            ))
            .into_any_element()
    }

    fn budget_row(&self, bot: &BotBudget, raise: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let company = self.current_company();
        let profile = company.and_then(|company| company.profile(&bot.id));
        let face = fox_avatar(&bot.name, profile.and_then(|p| p.portrait.as_ref()), 22.0);
        let share = bot.percent.map_or(0.0, |pct| pct as f32 / 100.0);
        let id = bot.id.clone();
        let picked = self.mode == crate::shell::CODE_MODE && self.budgets.picked.as_deref() == Some(bot.id.as_str());
        let to = profile.map(|fox| budget_raise(fox.budget)).unwrap_or(0.0);
        let raise_button = (raise && bot.limit.is_some() && to > 0.0).then(|| {
            let id = id.clone();
            let tip = String::from(t!("budgets.raise_to", amount = dollars(to)));
            let button = div()
                .id(gpui::SharedString::from(format!("budget-raise-{id}")))
                .flex_none()
                .px(px(10.0))
                .py(px(4.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .cursor_pointer()
                .hover(|style| style.bg(brand::panel_raised()))
                .child(t!("budgets.raise"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.raise_and_resume(&id, to, cx)
                }));
            crate::ui::tooltip::Tooltip::new(gpui::SharedString::from(format!("budget-raise-tip-{}", bot.id)), tip).trigger(button)
        });
        let row = div()
            .id(gpui::SharedString::from(format!("budget-{}", bot.id)))
            .flex()
            .items_center()
            .gap_3()
            .px_2()
            .py(px(7.0))
            .rounded(px(8.0))
            .when(raise, |this| this.bg(brand::panel_raised()))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x1a1a1d)))
            .on_click(cx.listener(move |this, _, window, cx| {
                // Only the top nav changes mode: in Code mode the row says where to change it.
                if this.mode == crate::shell::CODE_MODE {
                    this.budgets.picked = (this.budgets.picked.as_deref() != Some(id.as_str())).then(|| id.clone());
                    cx.notify();
                    return;
                }
                this.budgets.open = false;
                this.open_bot(&id, crate::shell::pages::bot_page::BotTab::Budget, window, cx)
            }))
            .child(face)
            .child(
                div()
                    .w(px(104.0))
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(bot.name.clone()))
                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(bot.status())),
            )
            .when(bot.limit.is_some(), |this| this.child(meter(110.0, share, fill_color(bot))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .font_features(fonts::numeric())
                    .text_xs()
                    .text_color(if raise { brand::fox_orange() } else { theme.muted_foreground })
                    .child(if bot.limit.is_some() { amounts(bot) } else { t!("budgets.no_budget", amount = dollars(bot.used)).into() }),
            )
            .children(raise_button);
        let row = crate::shell::pages::onboarding::probed(format!("budget-row-{}", bot.id), row);
        if !picked {
            return row.into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .child(row)
            .child(
                crate::shell::pages::onboarding::probed(
                    format!("budget-where-{}", bot.id),
                    div().px_2().pb_1().text_xs().text_color(theme.muted_foreground).child(t!("budgets.change_on_page", name = bot.name)),
                ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{BotBudget, needing_look, sorted};

    fn bot(name: &str, percent: Option<u64>, warns: bool, paused: bool) -> BotBudget {
        BotBudget {
            id: name.to_lowercase(),
            name: name.into(),
            used: 0.0,
            limit: percent.map(|_| 60.0),
            percent,
            warns,
            paused,
            live: 0,
        }
    }

    #[test]
    fn the_footer_names_paused_bots_first_then_the_most_used_past_their_alert() {
        let bots = vec![
            bot("Bram", Some(80), true, false),
            bot("Fern", Some(30), false, false),
            bot("Tansy", Some(100), true, true),
            bot("Juniper", Some(87), true, false),
        ];
        let names: Vec<&str> = needing_look(&bots).into_iter().map(|bot| bot.name.as_str()).collect();
        assert_eq!(names, ["Tansy", "Juniper", "Bram"]);
    }

    #[test]
    fn the_sheet_sorts_by_share_used_with_unbudgeted_bots_last_or_by_name() {
        let bots = vec![bot("Wren", None, false, false), bot("ash", Some(10), false, false), bot("Bram", Some(80), true, false)];
        let used: Vec<String> = sorted(bots.clone(), false).into_iter().map(|bot| bot.name).collect();
        assert_eq!(used, ["Bram", "ash", "Wren"]);
        let named: Vec<String> = sorted(bots, true).into_iter().map(|bot| bot.name).collect();
        assert_eq!(named, ["ash", "Bram", "Wren"]);
    }

    #[test]
    fn a_bot_reads_paused_its_live_sessions_or_idle() {
        let mut fern = bot("Fern", Some(10), false, false);
        assert_eq!(fern.status(), "idle");
        fern.live = 3;
        assert_eq!(fern.status(), "3 sessions live");
        fern.paused = true;
        assert_eq!(fern.status(), "paused");
    }
}
