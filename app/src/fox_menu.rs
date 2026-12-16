//! What the fox in the macOS menu bar shows: the globe, what needs you, the bots at work (or,
//! when all is quiet, what they finished today), today's spend and the commands. The Shell fills
//! a [`FoxMenu`] from what it has loaded ([`crate::shell`]'s `fox_menu`); `status_item` draws it
//! as a native menu and sends the picked [`FoxCommand`] back.

use std::path::PathBuf;

/// The most rows a section shows; the rest are a "N more…" row.
pub const MAX_NEEDS: usize = 6;
pub const MAX_BOTS: usize = 10;

/// What a row opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FoxTarget {
    /// A thing waiting on you, by its company's place in the list and the need's key.
    Need { company: usize, key: String },
    /// A bot's page.
    Bot { company: usize, fox: String },
    /// Needs you, for the rows past [`MAX_NEEDS`].
    MoreNeeds,
}

/// A row with a portrait, a title and a second, smaller line.
#[derive(Clone, Debug, PartialEq)]
pub struct FoxRow {
    pub target: FoxTarget,
    pub title: String,
    pub line: String,
    pub portrait: Option<PathBuf>,
}

/// A company's bots at work.
#[derive(Clone, Debug, PartialEq)]
pub struct FoxGroup {
    pub company: String,
    pub rows: Vec<FoxRow>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FoxMenu {
    /// The globes by name, and which one is active.
    pub globes: Vec<String>,
    pub globe: usize,
    pub needs: Vec<FoxRow>,
    /// The number beside the icon: what needs you, the same as the top bar's bell and the Dock.
    pub badge: usize,
    /// Bots running something, company by company.
    pub working: Vec<FoxGroup>,
    /// When nothing needs you and nothing runs: each bot's last finished task today, or Idle.
    pub today: Vec<FoxRow>,
    pub spent_today: f64,
    /// This month: spent, and the companies' monthly budgets added up (None: none set).
    pub month: (f64, Option<f64>),
    /// Settings › Notifications: Agent needs input, and Do Not Disturb.
    pub notify: bool,
    pub do_not_disturb: bool,
    /// A company is shown, so New task…, Message a bot… and Pause all bots… apply.
    pub has_company: bool,
}

impl FoxMenu {
    /// Something waits on you or runs: the menu lists it. Otherwise it shows the quiet day.
    pub fn busy(&self) -> bool {
        !self.needs.is_empty() || !self.working.is_empty()
    }

    /// The globe's name, for the top row.
    pub fn globe_name(&self) -> &str {
        self.globes.get(self.globe).map(String::as_str).unwrap_or("Loomfox")
    }

    /// "Spent today $18.40".
    pub fn spent_line(&self) -> String {
        format!("Spent today {}", dollars(self.spent_today))
    }

    /// "$212.00 of $400.00 this month", or "$212.00 this month" with no budget set.
    pub fn month_line(&self) -> String {
        match self.month.1 {
            Some(budget) => format!("{} of {} this month", dollars(self.month.0), dollars(budget)),
            None => format!("{} this month", dollars(self.month.0)),
        }
    }
}

/// What a click in the fox's menu asks the app to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FoxCommand {
    Open,
    Row(FoxTarget),
    Globe(usize),
    NewGlobe,
    ManageGlobes,
    FindCompany,
    Search,
    NewTask,
    MessageBot,
    PauseAll,
    Notify,
    DoNotDisturb,
    Settings,
    Quit,
}

/// One line of the menu, as [`layout`] places it; `status_item` draws each as macOS does.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Separator,
    /// A section's name, greyed out.
    Header(String),
    Item(Item),
    /// The globe row: its name, and the switcher under it.
    Submenu { text: String, entries: Vec<Entry> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// What the item is known by, to find what it does when picked.
    pub id: String,
    pub text: String,
    /// A second, smaller line under the text.
    pub line: Option<String>,
    pub portrait: Option<PathBuf>,
    /// Its shortcut, as muda writes it ("Alt+Cmd+F").
    pub keys: Option<String>,
    pub enabled: bool,
    /// Some for an item with a checkmark.
    pub checked: Option<bool>,
    /// None for a line that only shows something (today's spend).
    pub command: Option<FoxCommand>,
}

impl Item {
    fn new(id: impl Into<String>, text: impl Into<String>, command: FoxCommand) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            line: None,
            portrait: None,
            keys: None,
            enabled: true,
            checked: None,
            command: Some(command),
        }
    }

    fn keys(mut self, keys: &str) -> Self {
        self.keys = Some(keys.to_string());
        self
    }

    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    fn row(id: String, row: &FoxRow) -> Self {
        Self {
            line: (!row.line.is_empty()).then(|| row.line.clone()),
            portrait: row.portrait.clone(),
            ..Self::new(id, row.title.clone(), FoxCommand::Row(row.target.clone()))
        }
    }
}

/// GPUI's "alt-cmd-1" as muda writes it: "Alt+Cmd+1".
pub fn menu_keys(keys: &str) -> String {
    keys.split('-')
        .map(|part| match part {
            "alt" => "Alt".to_string(),
            "cmd" => "Cmd".to_string(),
            "ctrl" => "Ctrl".to_string(),
            "shift" => "Shift".to_string(),
            "," => "Comma".to_string(),
            other => other.to_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The menu's lines, top to bottom, as the two boards on the canvas's "macOS menus" page draw
/// them: busy (something waits or runs) and quiet.
pub fn layout(menu: &FoxMenu) -> Vec<Entry> {
    let mut out = Vec::new();

    // The globe, and the switcher under it.
    let mut globes: Vec<Entry> = menu
        .globes
        .iter()
        .enumerate()
        .map(|(ix, name)| {
            let mut item = Item::new(format!("globe-{ix}"), name.clone(), FoxCommand::Globe(ix)).checked(ix == menu.globe);
            item.keys = crate::app_menu::switch_globe_keys(ix).map(menu_keys);
            Entry::Item(item)
        })
        .collect();
    if !globes.is_empty() {
        globes.push(Entry::Separator);
    }
    globes.push(Entry::Item(Item::new("new-globe", "New Globe…", FoxCommand::NewGlobe)));
    globes.push(Entry::Item(Item::new("manage-globes", "Manage Globes…", FoxCommand::ManageGlobes)));
    out.push(Entry::Submenu { text: menu.globe_name().to_string(), entries: globes });
    out.push(Entry::Separator);

    if menu.busy() {
        if !menu.needs.is_empty() {
            out.push(Entry::Header("Needs You".into()));
            for (ix, need) in menu.needs.iter().take(MAX_NEEDS).enumerate() {
                out.push(Entry::Item(Item::row(format!("need-{ix}"), need)));
            }
            if menu.needs.len() > MAX_NEEDS {
                let more = format!("{} More…", menu.needs.len() - MAX_NEEDS);
                out.push(Entry::Item(Item::new("more-needs", more, FoxCommand::Row(FoxTarget::MoreNeeds))));
            }
            out.push(Entry::Separator);
        }
        let mut shown = 0;
        for (group_ix, group) in menu.working.iter().enumerate() {
            if shown >= MAX_BOTS {
                break;
            }
            out.push(Entry::Header(group.company.clone()));
            for (ix, bot) in group.rows.iter().take(MAX_BOTS - shown).enumerate() {
                out.push(Entry::Item(Item::row(format!("bot-{group_ix}-{ix}"), bot)));
                shown += 1;
            }
        }
        if !menu.working.is_empty() {
            out.push(Entry::Separator);
        }
    } else {
        out.push(Entry::Header("Nothing Needs You".into()));
        out.push(Entry::Separator);
        if !menu.today.is_empty() {
            out.push(Entry::Header("Today".into()));
            for (ix, bot) in menu.today.iter().take(MAX_BOTS).enumerate() {
                out.push(Entry::Item(Item::row(format!("today-{ix}"), bot)));
            }
            out.push(Entry::Separator);
        }
    }

    // Today's spend, and the month against the companies' budgets.
    out.push(Entry::Item(Item {
        line: Some(menu.month_line()),
        enabled: false,
        command: None,
        ..Item::new("spend", menu.spent_line(), FoxCommand::Open)
    }));
    out.push(Entry::Separator);

    if !menu.busy() {
        out.push(Entry::Item(Item::new("notify", "Notify Me When a Bot Needs Me", FoxCommand::Notify).checked(menu.notify)));
        out.push(Entry::Item(Item::new("dnd", "Do Not Disturb", FoxCommand::DoNotDisturb).checked(menu.do_not_disturb)));
        out.push(Entry::Separator);
    }

    out.push(Entry::Item(Item::new("find-company", "Find a Company…", FoxCommand::FindCompany).keys("Alt+Cmd+F")));
    out.push(Entry::Item(Item::new("search", "Search…", FoxCommand::Search).keys("Cmd+K")));
    out.push(Entry::Separator);
    out.push(Entry::Item(Item::new("new-task", "New Task…", FoxCommand::NewTask).keys("Cmd+N").enabled(menu.has_company)));
    out.push(Entry::Item(Item::new("message-bot", "Message a Bot…", FoxCommand::MessageBot).enabled(menu.has_company)));
    if menu.busy() {
        let pause = Item::new("pause-all", "Pause All Bots…", FoxCommand::PauseAll);
        out.push(Entry::Item(pause.keys("Alt+Cmd+P").enabled(menu.has_company)));
    }
    out.push(Entry::Separator);
    out.push(Entry::Item(Item::new("open", "Open Loomfox", FoxCommand::Open).keys("Cmd+O")));
    out.push(Entry::Item(Item::new("settings", "Settings…", FoxCommand::Settings).keys("Cmd+Comma")));
    out.push(Entry::Separator);
    out.push(Entry::Item(Item::new("quit", "Quit Loomfox", FoxCommand::Quit).keys("Cmd+Q")));
    out
}

/// What the item `id` does, wherever it is in the menu.
#[cfg(any(test, feature = "screenshot"))]
pub fn command(entries: &[Entry], id: &str) -> Option<FoxCommand> {
    entries.iter().find_map(|entry| match entry {
        Entry::Item(item) if item.id == id => item.command.clone(),
        Entry::Submenu { entries, .. } => command(entries, id),
        _ => None,
    })
}

/// The menu as text, one line per entry ("[x] Do Not Disturb", "Search…  Cmd+K", a row's
/// second line after " / "): what the tests and the screenshot harness read.
#[cfg(any(test, feature = "screenshot"))]
pub fn outline(entries: &[Entry]) -> Vec<String> {
    fn lines(entries: &[Entry], depth: usize, out: &mut Vec<String>) {
        let pad = "  ".repeat(depth);
        for entry in entries {
            match entry {
                Entry::Separator => out.push(format!("{pad}----")),
                Entry::Header(text) => out.push(format!("{pad}# {text}")),
                Entry::Submenu { text, entries } => {
                    out.push(format!("{pad}{text} >"));
                    lines(entries, depth + 1, out);
                },
                Entry::Item(item) => {
                    let check = match item.checked {
                        Some(true) => "[x] ",
                        Some(false) => "[ ] ",
                        None => "",
                    };
                    let line = item.line.as_deref().map(|line| format!(" / {line}")).unwrap_or_default();
                    let keys = item.keys.as_deref().map(|keys| format!("  {keys}")).unwrap_or_default();
                    let grey = if item.enabled { "" } else { "  (grey)" };
                    out.push(format!("{pad}{check}{}{line}{keys}{grey}", item.text));
                },
            }
        }
    }
    let mut out = Vec::new();
    lines(entries, 0, &mut out);
    out
}

pub fn dollars(usd: f64) -> String {
    format!("${usd:.2}")
}

/// `text` cut to `max` characters, with an ellipsis when it was longer.
pub fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spend_lines_say_today_and_the_month_against_its_budgets() {
        let mut menu = FoxMenu { spent_today: 18.4, month: (212.0, Some(400.0)), ..Default::default() };
        assert_eq!(menu.spent_line(), "Spent today $18.40");
        assert_eq!(menu.month_line(), "$212.00 of $400.00 this month");
        menu.month.1 = None;
        assert_eq!(menu.month_line(), "$212.00 this month");
    }

    #[test]
    fn quiet_means_nothing_waits_and_nothing_runs() {
        let mut menu = FoxMenu::default();
        assert!(!menu.busy());
        menu.working.push(FoxGroup { company: "Den Labs".into(), rows: Vec::new() });
        assert!(menu.busy());
    }

    fn bot(company: usize, name: &str, line: &str) -> FoxRow {
        FoxRow {
            target: FoxTarget::Bot { company, fox: name.to_lowercase() },
            title: name.into(),
            line: line.into(),
            portrait: None,
        }
    }

    fn globes() -> FoxMenu {
        FoxMenu {
            globes: vec!["Personal".into(), "Den Labs".into()],
            globe: 0,
            has_company: true,
            spent_today: 18.4,
            month: (212.0, Some(400.0)),
            notify: true,
            ..FoxMenu::default()
        }
    }

    #[test]
    fn something_needs_you_reads_as_its_board() {
        let mut menu = globes();
        menu.needs.push(FoxRow {
            target: FoxTarget::Need { company: 0, key: "approval-3".into() },
            title: "Scout: keep the old checkout flow?".into(),
            line: "Kitsune Studio · KTS-21".into(),
            portrait: None,
        });
        menu.working.push(FoxGroup { company: "Kitsune Studio".into(), rows: vec![bot(0, "Wren", "EP16 thumbnails · Working")] });
        let lines = outline(&layout(&menu));
        assert_eq!(
            lines,
            [
                "Personal >",
                "  [x] Personal  Alt+Cmd+1",
                "  [ ] Den Labs  Alt+Cmd+2",
                "  ----",
                "  New Globe…",
                "  Manage Globes…",
                "----",
                "# Needs You",
                "Scout: keep the old checkout flow? / Kitsune Studio · KTS-21",
                "----",
                "# Kitsune Studio",
                "Wren / EP16 thumbnails · Working",
                "----",
                "Spent today $18.40 / $212.00 of $400.00 this month  (grey)",
                "----",
                "Find a Company…  Alt+Cmd+F",
                "Search…  Cmd+K",
                "----",
                "New Task…  Cmd+N",
                "Message a Bot…",
                "Pause All Bots…  Alt+Cmd+P",
                "----",
                "Open Loomfox  Cmd+O",
                "Settings…  Cmd+Comma",
                "----",
                "Quit Loomfox  Cmd+Q",
            ]
        );
    }

    #[test]
    fn a_quiet_day_reads_as_its_board() {
        let mut menu = globes();
        menu.today = vec![bot(0, "Fern", "Booking form · 09:40"), bot(0, "Reed", "Idle")];
        let lines = outline(&layout(&menu));
        let from = lines.iter().position(|line| line == "# Nothing Needs You").unwrap();
        assert_eq!(
            lines[from..from + 13],
            [
                "# Nothing Needs You",
                "----",
                "# Today",
                "Fern / Booking form · 09:40",
                "Reed / Idle",
                "----",
                "Spent today $18.40 / $212.00 of $400.00 this month  (grey)",
                "----",
                "[x] Notify Me When a Bot Needs Me",
                "[ ] Do Not Disturb",
                "----",
                "Find a Company…  Alt+Cmd+F",
                "Search…  Cmd+K",
            ]
        );
        assert!(!lines.iter().any(|line| line.starts_with("Pause All Bots")), "nothing runs, so nothing to pause");
    }

    #[test]
    fn many_needs_end_in_a_more_row_and_every_item_finds_its_command() {
        let mut menu = globes();
        for n in 0..MAX_NEEDS + 2 {
            menu.needs.push(FoxRow {
                target: FoxTarget::Need { company: 0, key: format!("mail-{n}") },
                title: format!("Need {n}"),
                line: String::new(),
                portrait: None,
            });
        }
        let entries = layout(&menu);
        assert!(outline(&entries).contains(&"2 More…".to_string()));
        assert_eq!(command(&entries, "more-needs"), Some(FoxCommand::Row(FoxTarget::MoreNeeds)));
        assert_eq!(command(&entries, "need-0"), Some(FoxCommand::Row(FoxTarget::Need { company: 0, key: "mail-0".into() })));
        assert_eq!(command(&entries, "globe-1"), Some(FoxCommand::Globe(1)), "found inside the globe's submenu");
        assert_eq!(command(&entries, "spend"), None, "today's spend only shows");
        // Quit keeps every session: there is no quit that ends them.
        assert_eq!(command(&entries, "quit"), Some(FoxCommand::Quit));
        assert!(outline(&entries).contains(&"Quit Loomfox  Cmd+Q".to_string()));
        assert_eq!(command(&entries, "quit-completely"), None);
        assert!(!outline(&entries).iter().any(|line| line.contains("Quit Completely")));
    }

    #[test]
    fn app_shortcuts_read_as_the_menu_writes_them() {
        assert_eq!(menu_keys("alt-cmd-1"), "Alt+Cmd+1");
    }

    #[test]
    fn long_text_is_clipped_with_an_ellipsis() {
        assert_eq!(clip("Pricing page", 20), "Pricing page");
        assert_eq!(clip("Keep the old checkout flow for now?", 16), "Keep the old ch…");
    }
}
