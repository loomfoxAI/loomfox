//! The Loomfox Cloud computer (Pro) as the app sees it: the wire shapes of
//! `GET /v1/cloud/computer` and `GET /v1/cloud/computer/usage`, the one screen each server
//! state shows, and the buttons each screen allows. No UI and no network here, so all of it is
//! tested without a window.
//!
//! The server is the only source of numbers: hours are its seconds, money its cents, disk its
//! gigabytes. The app formats them and never works money out itself.

use serde::{Deserialize, Serialize};

/// How long a cancelled computer's disk is kept, read-only, before it is deleted. Only used to
/// show the date on the cancel sheet before the cancel; once cancelled the server's
/// `delete_after` is shown instead.
pub const RETAIN_DAYS: u64 = 30;

/// The computer's state on the server. A state this app doesn't know fails to read, so the row
/// keeps the last state it knew and says it can't reach Cloud.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputerState {
    Provisioning,
    Suspended,
    Running,
    PausedPayment,
    Retained,
    Deleted,
}

impl ComputerState {
    pub const ALL: [ComputerState; 6] = [
        ComputerState::Provisioning,
        ComputerState::Suspended,
        ComputerState::Running,
        ComputerState::PausedPayment,
        ComputerState::Retained,
        ComputerState::Deleted,
    ];
}

/// `GET /v1/cloud/computer`. The optional fields are left empty until the server has them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Computer {
    pub id: String,
    pub state: ComputerState,
    pub cpus: u32,
    pub memory_mb: u32,
    /// The disk as it is now, in GB.
    pub disk_gb: i32,
    pub max_disk_gb: i32,
    pub region: String,
    #[serde(default)]
    pub pause_reason: Option<String>,
    #[serde(default)]
    pub awake_since: Option<String>,
    /// None until the computer has run once.
    #[serde(default)]
    pub last_activity_at: Option<String>,
    /// Set while retained: when the disk is deleted.
    #[serde(default)]
    pub delete_after: Option<String>,
    pub created_at: String,
    /// Whether the machine has signed in to Cloud once. Until then it isn't a device yet.
    #[serde(default)]
    pub enrolled: bool,
    /// When a cancel at the period's end takes effect.
    #[serde(default)]
    pub cancel_at: Option<String>,
    /// The end of the Pro period paid for: when it renews.
    #[serde(default)]
    pub period_end: Option<String>,
    /// None until the price is set: then no price shows.
    #[serde(default)]
    pub plan_price_cents: Option<i64>,
    /// How much of the disk is used, in GB.
    #[serde(default)]
    pub disk_used_gb: Option<f64>,
    /// CPU and memory in use, from the machine's latest report. None from a server that doesn't
    /// send it yet, or before the machine has reported.
    #[serde(default)]
    pub load: Option<Load>,
}

/// The `load` of `GET /v1/cloud/computer`: CPU and memory in use on the Cloud computer, as its
/// machine last reported. The machine reports only while a bot works, so the server marks a
/// sample `stale` once it is old or the computer isn't running.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Load {
    /// Share of the computer's CPU in use, 0 to 100.
    #[serde(default)]
    pub cpu_percent: Option<f64>,
    #[serde(default)]
    pub memory_used_mb: Option<u32>,
    #[serde(default)]
    pub memory_total_mb: Option<u32>,
    pub measured_at: String,
    /// Missing reads as stale: a number is only shown when the server says it is current.
    #[serde(default = "stale_unless_said")]
    pub stale: bool,
}

fn stale_unless_said() -> bool {
    true
}

/// What a CPU or memory meter shows. Never a number that isn't now: no 0% for a computer that
/// is asleep, idle or out of reach.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Meter {
    /// In use now, 0 to 100.
    Percent(f64),
    /// The computer is asleep.
    Asleep,
    /// Awake with no bot at work: the machine sends nothing then, so there is no number.
    Idle,
    /// Not known: Cloud can't be reached, the server doesn't send it, or the state has none.
    Unknown,
}

/// The CPU meter. `stale` is a reading that is the last one known (Cloud can't be reached).
pub fn cpu_meter(computer: &Computer, stale: bool) -> Meter {
    meter(computer, stale, |load| load.cpu_percent)
}

/// The memory meter: memory in use as a share of the computer's.
pub fn memory_meter(computer: &Computer, stale: bool) -> Meter {
    meter(computer, stale, |load| match (load.memory_used_mb, load.memory_total_mb) {
        (Some(used), Some(total)) if total > 0 => Some(f64::from(used) / f64::from(total) * 100.0),
        _ => None,
    })
}

#[deny(clippy::wildcard_enum_match_arm)]
fn meter(computer: &Computer, stale: bool, pick: fn(&Load) -> Option<f64>) -> Meter {
    if stale {
        return Meter::Unknown;
    }
    match computer.state {
        ComputerState::Suspended => Meter::Asleep,
        ComputerState::Running => match computer.load.as_ref() {
            None => Meter::Unknown,
            Some(load) if load.stale => Meter::Idle,
            Some(load) => pick(load).filter(|p| p.is_finite()).map_or(Meter::Unknown, |p| Meter::Percent(p.clamp(0.0, 100.0))),
        },
        ComputerState::Provisioning | ComputerState::PausedPayment | ComputerState::Retained | ComputerState::Deleted => Meter::Unknown,
    }
}

/// How a meter's bar is coloured: plenty of room, busy, or nearly full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Room,
    Busy,
    Full,
}

/// From 75% a meter is busy, from 90% nearly full.
pub fn health(percent: f64) -> Health {
    if percent >= 90.0 {
        Health::Full
    } else if percent >= 75.0 {
        Health::Busy
    } else {
        Health::Room
    }
}

/// A percent as shown: whole, rounded, "34%". Never "0%" for a little use: under 1 shows "<1%".
pub fn percent(p: f64) -> String {
    if p > 0.0 && p < 0.5 { "<1%".into() } else { format!("{:.0}%", p.round()) }
}

/// `GET /v1/cloud/computer/usage`: this month's (UTC) active time and what it costs past Pro.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub period_start: String,
    pub period_end: String,
    pub active_seconds: i64,
    pub included_seconds: i64,
    pub overage_seconds: i64,
    pub overage_cents: i64,
    pub overage_cents_per_hour: i64,
    pub monthly_spend_cap_cents: i64,
    pub spend_cap_reached: bool,
}

/// The one thing the Cloud computer's row and page show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    SettingUp,
    /// Set up and never woken yet.
    Ready,
    Asleep,
    Working,
    /// Asleep, and won't wake until the cap is raised or the month ends.
    PausedCap,
    /// A payment failed; the data is kept.
    PausedPayment,
    /// Pro is cancelled and the computer stops at the period's end.
    Cancelling,
    /// Cancelled: the disk is kept read-only until it is deleted.
    KeptReadOnly,
    /// Deleted: nothing is shown.
    Gone,
}

impl Screen {
    pub const ALL: [Screen; 9] = [
        Screen::SettingUp,
        Screen::Ready,
        Screen::Asleep,
        Screen::Working,
        Screen::PausedCap,
        Screen::PausedPayment,
        Screen::Cancelling,
        Screen::KeptReadOnly,
        Screen::Gone,
    ];
}

/// Which screen a computer shows. Every state is matched by name, so a state added on the
/// server doesn't compile here until it has a screen. Payment wins over the cap, and the cap
/// over a cancel.
#[deny(clippy::wildcard_enum_match_arm)]
pub fn screen(computer: &Computer, usage: Option<&Usage>) -> Screen {
    let capped = usage.is_some_and(|usage| usage.spend_cap_reached);
    let cancelling = computer.cancel_at.is_some();
    match computer.state {
        ComputerState::Deleted => Screen::Gone,
        ComputerState::Retained => Screen::KeptReadOnly,
        ComputerState::PausedPayment => Screen::PausedPayment,
        ComputerState::Provisioning => Screen::SettingUp,
        ComputerState::Suspended if capped => Screen::PausedCap,
        ComputerState::Suspended | ComputerState::Running if cancelling => Screen::Cancelling,
        ComputerState::Running => Screen::Working,
        ComputerState::Suspended if computer.last_activity_at.is_none() => Screen::Ready,
        ComputerState::Suspended => Screen::Asleep,
    }
}

/// A button on the Cloud computer's row, page or cancel sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// Opens the computer's page.
    Details,
    RaiseCap,
    UpdateCard,
    Download,
    /// Opens the cancel sheet.
    CancelPro,
    /// Takes back a cancel at the period's end.
    KeepPro,
    /// Change on the page's spend cap line.
    ChangeCap,
}

/// The row's buttons, main one first.
#[deny(clippy::wildcard_enum_match_arm)]
pub fn row_actions(screen: Screen) -> &'static [Action] {
    match screen {
        Screen::SettingUp | Screen::Gone => &[],
        Screen::Ready | Screen::Asleep | Screen::Working | Screen::Cancelling => &[Action::Details],
        Screen::PausedCap => &[Action::RaiseCap, Action::Details],
        Screen::PausedPayment => &[Action::UpdateCard, Action::Details],
        Screen::KeptReadOnly => &[Action::Download, Action::Details],
    }
}

/// The page's buttons. Once Pro is cancelled, Keep Pro takes Cancel Pro's place, whatever else
/// holds.
pub fn page_actions(computer: &Computer, usage: Option<&Usage>) -> Vec<Action> {
    let mut actions = screen_page_actions(screen(computer, usage)).to_vec();
    if computer.cancel_at.is_some() {
        for action in &mut actions {
            if *action == Action::CancelPro {
                *action = Action::KeepPro;
            }
        }
    }
    actions
}

#[deny(clippy::wildcard_enum_match_arm)]
fn screen_page_actions(screen: Screen) -> &'static [Action] {
    match screen {
        Screen::SettingUp | Screen::Gone => &[],
        Screen::Ready | Screen::Asleep | Screen::Working => &[Action::CancelPro, Action::ChangeCap],
        Screen::PausedCap => &[Action::RaiseCap, Action::CancelPro, Action::ChangeCap],
        Screen::PausedPayment => &[Action::UpdateCard, Action::CancelPro, Action::ChangeCap],
        Screen::Cancelling => &[Action::KeepPro, Action::ChangeCap],
        Screen::KeptReadOnly => &[Action::Download],
    }
}

/// What raises a Needs you item and a notification. It clears when the screen moves on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alert {
    Cap,
    Payment,
}

impl Alert {
    /// Its key in Needs you and the bell: one per account, whatever company is shown.
    pub fn key(self) -> &'static str {
        match self {
            Alert::Cap => "cloud-computer-cap",
            Alert::Payment => "cloud-computer-payment",
        }
    }
}

#[deny(clippy::wildcard_enum_match_arm)]
pub fn alert(screen: Screen) -> Option<Alert> {
    match screen {
        Screen::PausedCap => Some(Alert::Cap),
        Screen::PausedPayment => Some(Alert::Payment),
        Screen::SettingUp
        | Screen::Ready
        | Screen::Asleep
        | Screen::Working
        | Screen::Cancelling
        | Screen::KeptReadOnly
        | Screen::Gone => None,
    }
}

/// The computer and its month, as last read together.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub computer: Computer,
    pub usage: Option<Usage>,
}

/// What the app last heard from Loomfox Cloud.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    /// Not signed in to Loomfox Cloud (today: always).
    SignedOut,
    /// Signed in; the account has no Cloud computer.
    NoComputer,
    Fresh(Known),
    /// Cloud didn't answer (or answered something unreadable): what was known before, if anything.
    Unreachable(Option<Known>),
}

impl Reading {
    /// A failed read keeps what was known.
    pub fn failed(self) -> Reading {
        match self {
            Reading::Fresh(known) | Reading::Unreachable(Some(known)) => Reading::Unreachable(Some(known)),
            Reading::SignedOut | Reading::NoComputer | Reading::Unreachable(None) => Reading::Unreachable(None),
        }
    }
}

/// What Settings › Computers & phones draws for the Cloud computer.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown<'a> {
    /// No row: signed out, no computer, or deleted.
    Nothing,
    /// The row for `screen`. `stale` says the state is the last one known, not a fresh one.
    Row { screen: Screen, known: &'a Known, stale: bool },
    /// Cloud can't be reached and no state is known: a row with no state.
    CantReach,
}

pub fn shown(reading: &Reading) -> Shown<'_> {
    fn row(known: &Known, stale: bool) -> Shown<'_> {
        match screen(&known.computer, known.usage.as_ref()) {
            Screen::Gone => Shown::Nothing,
            screen => Shown::Row { screen, known, stale },
        }
    }
    match reading {
        Reading::SignedOut | Reading::NoComputer => Shown::Nothing,
        Reading::Fresh(known) => row(known, false),
        Reading::Unreachable(Some(known)) => row(known, true),
        Reading::Unreachable(None) => Shown::CantReach,
    }
}

/// The Needs you item a reading raises, if any: from the last state known, so a capped
/// computer stays in Needs you while Cloud can't be reached.
pub fn alert_of(reading: &Reading) -> Option<Alert> {
    match shown(reading) {
        Shown::Row { screen, .. } => alert(screen),
        Shown::Nothing | Shown::CantReach => None,
    }
}

/// The spend caps Change offers, in cents.
pub const CAPS: [i64; 5] = [2_000, 5_000, 10_000, 20_000, 50_000];

/// What Raise the cap sets it to: the next of [`CAPS`] above `cents`, else twice it.
pub fn next_cap(cents: i64) -> i64 {
    CAPS.into_iter().find(|cap| *cap > cents).unwrap_or(cents.max(1).saturating_mul(2))
}

/// Disk use as the server reports it: whole GB as "14", otherwise to a tenth, "13.6".
pub fn gb(used: f64) -> String {
    if used.fract() == 0.0 { format!("{used:.0}") } else { format!("{used:.1}") }
}

/// `cents` as dollars: "$20", "$2.60".
pub fn dollars(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let cents = cents.unsigned_abs();
    if cents.is_multiple_of(100) { format!("{sign}${}", cents / 100) } else { format!("{sign}${}.{:02}", cents / 100, cents % 100) }
}

/// Seconds as hours to a tenth, rounded down so it never shows more than was used: "12",
/// "12.3".
pub fn hours(seconds: i64) -> String {
    let tenths = seconds.max(0).unsigned_abs() / 360;
    if tenths.is_multiple_of(10) { format!("{}", tenths / 10) } else { format!("{}.{}", tenths / 10, tenths % 10) }
}

/// How full a bar is, 0 to 1.
pub fn fraction(part: i64, whole: i64) -> f32 {
    if whole <= 0 { return 0.0 }
    (part.max(0) as f32 / whole as f32).min(1.0)
}

/// The UTC month (1 to 12) and day of an RFC 3339 time, `days` later. UTC, so the month's
/// first day isn't shown as the last day of the month before.
pub fn utc_month_day(at: &str, days: u64) -> Option<(usize, u32)> {
    let secs = crate::time::parse_rfc3339(at)? + days * 86_400;
    let (date, _) = crate::time::civil(secs);
    Some((date.get(5..7)?.parse().ok()?, date.get(8..10)?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn computer(state: ComputerState) -> Computer {
        Computer {
            id: "c1".into(),
            state,
            cpus: 4,
            memory_mb: 8192,
            disk_gb: 20,
            max_disk_gb: 50,
            region: "nrt".into(),
            pause_reason: None,
            awake_since: None,
            last_activity_at: Some("2026-12-23T05:20:00Z".into()),
            delete_after: None,
            created_at: "2026-12-01T00:00:00Z".into(),
            cancel_at: None,
            period_end: None,
            plan_price_cents: None,
            enrolled: true,
            disk_used_gb: None,
            load: None,
        }
    }

    fn load(stale: bool) -> Load {
        Load { cpu_percent: Some(34.2), memory_used_mb: Some(3360), memory_total_mb: Some(8192), measured_at: "2026-12-23T05:20:00Z".into(), stale }
    }

    #[test]
    fn meters_show_a_number_only_while_awake_with_a_current_sample() {
        let running = |load| Computer { load, ..computer(ComputerState::Running) };
        // Awake, a bot at work: the numbers.
        let awake = running(Some(load(false)));
        assert_eq!(cpu_meter(&awake, false), Meter::Percent(34.2));
        assert!(matches!(memory_meter(&awake, false), Meter::Percent(p) if (p - 41.015625).abs() < 1e-9));
        // Awake with no bot at work: the machine sent nothing lately, so no number.
        assert_eq!(cpu_meter(&running(Some(load(true))), false), Meter::Idle);
        assert_eq!(memory_meter(&running(Some(load(true))), false), Meter::Idle);
        // Asleep: even a sample the server calls current shows no number.
        let asleep = Computer { load: Some(load(false)), ..computer(ComputerState::Suspended) };
        assert_eq!((cpu_meter(&asleep, false), memory_meter(&asleep, false)), (Meter::Asleep, Meter::Asleep));
        // Unknown: Cloud out of reach, a server that sends no load, a first sample with no CPU.
        assert_eq!((cpu_meter(&awake, true), memory_meter(&awake, true)), (Meter::Unknown, Meter::Unknown));
        assert_eq!((cpu_meter(&asleep, true), memory_meter(&asleep, true)), (Meter::Unknown, Meter::Unknown));
        assert_eq!(cpu_meter(&running(None), false), Meter::Unknown);
        assert_eq!(cpu_meter(&running(Some(Load { cpu_percent: None, ..load(false) })), false), Meter::Unknown);
        assert_eq!(memory_meter(&running(Some(Load { memory_total_mb: Some(0), ..load(false) })), false), Meter::Unknown);
        for state in [ComputerState::Provisioning, ComputerState::PausedPayment, ComputerState::Retained, ComputerState::Deleted] {
            assert_eq!(cpu_meter(&Computer { load: Some(load(false)), ..computer(state) }, false), Meter::Unknown, "{state:?}");
        }
    }

    #[test]
    fn reads_load_and_takes_a_missing_stale_as_stale() {
        let body = r#"{"id":"c","state":"running","cpus":4,"memory_mb":8192,"disk_gb":20,"max_disk_gb":50,"region":"nrt","created_at":"2026-12-01T00:00:00Z",
            "load":{"cpu_percent":34.5,"memory_used_mb":3360,"memory_total_mb":8192,"measured_at":"2026-12-23T05:20:00Z","stale":false}}"#;
        let computer: Computer = serde_json::from_str(body).unwrap();
        assert_eq!(cpu_meter(&computer, false), Meter::Percent(34.5));
        let unsaid: Computer = serde_json::from_str(&body.replace(r#","stale":false"#, "")).unwrap();
        assert_eq!(cpu_meter(&unsaid, false), Meter::Idle);
        let first: Computer = serde_json::from_str(&body.replace(r#""cpu_percent":34.5,"#, "")).unwrap();
        assert_eq!(first.load.unwrap().cpu_percent, None);
    }

    #[test]
    fn health_and_percent_words() {
        assert_eq!((health(0.0), health(74.9), health(75.0), health(89.9), health(90.0), health(100.0)), (Health::Room, Health::Room, Health::Busy, Health::Busy, Health::Full, Health::Full));
        assert_eq!((percent(34.2), percent(0.0), percent(0.3), percent(0.6), percent(99.6)), ("34%".into(), "0%".into(), "<1%".into(), "1%".into(), "100%".into()));
    }

    fn usage(capped: bool) -> Usage {
        Usage {
            period_start: "2026-12-01T00:00:00Z".into(),
            period_end: "2027-01-01T00:00:00Z".into(),
            active_seconds: 43_200,
            included_seconds: 108_000,
            overage_seconds: 0,
            overage_cents: 0,
            overage_cents_per_hour: 40,
            monthly_spend_cap_cents: 2_000,
            spend_cap_reached: capped,
        }
    }

    #[test]
    fn reads_what_the_server_sends_today() {
        let body = r#"{"id":"c1","state":"paused_payment","size":"standard","cpus":4,"memory_mb":8192,"disk_gb":20,"max_disk_gb":50,
            "region":"nrt","device_id":"d1","pause_reason":"payment","awake_since":null,"last_activity_at":null,"delete_after":null,
            "created_at":"2026-12-01T00:00:00Z"}"#;
        let read: Computer = serde_json::from_str(body).unwrap();
        assert_eq!(read.state, ComputerState::PausedPayment);
        assert_eq!((read.cancel_at, read.enrolled), (None, false));
        let full: Computer = serde_json::from_str(&body.replace(r#""created_at""#, r#""disk_used_gb":13.6,"created_at""#)).unwrap();
        assert_eq!(full.disk_used_gb, Some(13.6));
        let usage: Usage = serde_json::from_str(
            r#"{"period_start":"2026-12-01T00:00:00Z","period_end":"2027-01-01T00:00:00Z","active_seconds":131400,
            "included_seconds":108000,"overage_seconds":23400,"overage_cents":260,"overage_cents_per_hour":40,
            "monthly_spend_cap_cents":2000,"spend_cap_reached":false}"#,
        )
        .unwrap();
        assert_eq!((usage.overage_cents, usage.monthly_spend_cap_cents), (260, 2000));
    }

    #[test]
    fn a_state_the_app_doesnt_know_fails_to_read() {
        assert!(serde_json::from_str::<ComputerState>(r#""hibernating""#).is_err());
        for state in ComputerState::ALL {
            let text = serde_json::to_string(&state).unwrap();
            assert_eq!(serde_json::from_str::<ComputerState>(&text).unwrap(), state);
        }
    }

    // A2: one test per screen.
    #[test]
    fn each_state_has_its_screen() {
        let fresh = Computer { last_activity_at: None, ..computer(ComputerState::Suspended) };
        assert_eq!(screen(&computer(ComputerState::Provisioning), None), Screen::SettingUp);
        assert_eq!(screen(&fresh, Some(&usage(false))), Screen::Ready);
        assert_eq!(screen(&computer(ComputerState::Suspended), Some(&usage(false))), Screen::Asleep);
        assert_eq!(screen(&computer(ComputerState::Running), Some(&usage(false))), Screen::Working);
        assert_eq!(screen(&computer(ComputerState::Suspended), Some(&usage(true))), Screen::PausedCap);
        assert_eq!(screen(&computer(ComputerState::PausedPayment), Some(&usage(true))), Screen::PausedPayment);
        let cancelled = Computer { cancel_at: Some("2027-01-23T00:00:00Z".into()), ..computer(ComputerState::Running) };
        assert_eq!(screen(&cancelled, Some(&usage(false))), Screen::Cancelling);
        assert_eq!(screen(&computer(ComputerState::Retained), None), Screen::KeptReadOnly);
        assert_eq!(screen(&computer(ComputerState::Deleted), None), Screen::Gone);
    }

    #[test]
    fn a_new_month_with_no_hours_is_still_asleep_not_ready() {
        let month = Usage { active_seconds: 0, ..usage(false) };
        assert_eq!(screen(&computer(ComputerState::Suspended), Some(&month)), Screen::Asleep);
    }

    // A1: no row without a computer, and no row when signed out.
    #[test]
    fn the_row_shows_only_with_a_computer() {
        assert_eq!(shown(&Reading::SignedOut), Shown::Nothing);
        assert_eq!(shown(&Reading::NoComputer), Shown::Nothing);
        let gone = Reading::Fresh(Known { computer: computer(ComputerState::Deleted), usage: None });
        assert_eq!(shown(&gone), Shown::Nothing);
        let asleep = Reading::Fresh(Known { computer: computer(ComputerState::Suspended), usage: Some(usage(false)) });
        assert!(matches!(shown(&asleep), Shown::Row { screen: Screen::Asleep, stale: false, .. }));
    }

    // A6: unreachable keeps the last state, and never makes one up.
    #[test]
    fn unreachable_keeps_the_last_state_and_never_invents_asleep() {
        let working = Reading::Fresh(Known { computer: computer(ComputerState::Running), usage: Some(usage(false)) });
        assert!(matches!(shown(&working.failed()), Shown::Row { screen: Screen::Working, stale: true, .. }));
        assert_eq!(shown(&Reading::SignedOut.failed()), Shown::CantReach);
        assert_eq!(shown(&Reading::Unreachable(None).failed()), Shown::CantReach);
    }

    // A4 and A5, by name.
    #[test]
    fn buttons_and_alerts_follow_the_screen() {
        assert_eq!(row_actions(Screen::PausedCap), &[Action::RaiseCap, Action::Details]);
        assert_eq!(row_actions(Screen::PausedPayment), &[Action::UpdateCard, Action::Details]);
        assert_eq!(row_actions(Screen::KeptReadOnly), &[Action::Download, Action::Details]);
        assert_eq!(row_actions(Screen::Asleep), &[Action::Details]);
        assert_eq!(alert(Screen::PausedCap), Some(Alert::Cap));
        assert_eq!(alert(Screen::PausedPayment), Some(Alert::Payment));
        // Resolved: the alert goes with the screen.
        assert_eq!(alert(Screen::Asleep), None);
    }

    #[test]
    fn the_alert_follows_the_reading_and_raising_steps_up() {
        let capped = Reading::Fresh(Known { computer: computer(ComputerState::Suspended), usage: Some(usage(true)) });
        assert_eq!(alert_of(&capped), Some(Alert::Cap));
        assert_eq!(alert_of(&capped.clone().failed()), Some(Alert::Cap));
        assert_eq!(alert_of(&Reading::SignedOut), None);
        assert_eq!(alert_of(&Reading::Unreachable(None)), None);
        assert_eq!((next_cap(2_000), next_cap(3_000), next_cap(50_000)), (5_000, 5_000, 100_000));
    }

    // A3: the server's numbers, formatted.
    #[test]
    fn numbers_are_the_servers_formatted() {
        assert_eq!(dollars(2_000), "$20");
        assert_eq!(dollars(260), "$2.60");
        assert_eq!(dollars(5), "$0.05");
        assert_eq!((gb(14.0), gb(13.64), gb(0.0)), ("14".into(), "13.6".into(), "0".into()));
        assert_eq!(dollars(2_900), "$29");
        assert_eq!(hours(43_200), "12");
        assert_eq!(hours(44_280), "12.3");
        assert_eq!(hours(131_400), "36.5");
        assert_eq!(hours(359), "0");
        assert_eq!(hours(108_000), "30");
        assert_eq!(fraction(80, 30), 1.0);
        assert_eq!(fraction(1, 0), 0.0);
    }

    #[test]
    fn dates_are_utc_and_the_cancel_sheet_adds_thirty_days() {
        assert_eq!(utc_month_day("2027-01-01T00:00:00Z", 0), Some((1, 1)));
        assert_eq!(utc_month_day("2027-01-23T00:00:00Z", RETAIN_DAYS), Some((2, 22)));
        assert_eq!(utc_month_day("nonsense", 0), None);
    }

    fn any_state() -> impl Strategy<Value = ComputerState> {
        proptest::sample::select(ComputerState::ALL.to_vec())
    }

    fn any_known() -> impl Strategy<Value = Known> {
        (any_state(), any::<bool>(), any::<bool>(), proptest::option::of(any::<bool>())).prop_map(|(state, woken, cancelled, capped)| Known {
            computer: Computer {
                last_activity_at: woken.then(|| "2026-12-23T05:20:00Z".into()),
                cancel_at: cancelled.then(|| "2027-01-23T00:00:00Z".into()),
                ..computer(state)
            },
            usage: capped.map(usage),
        })
    }

    proptest! {
        /// A2: the screen chosen is the one screen whose rule holds. The rules are written out
        /// again here, apart from `screen`.
        #[test]
        fn exactly_one_screen_rule_holds(known in any_known()) {
            let c = &known.computer;
            let capped = known.usage.as_ref().is_some_and(|usage| usage.spend_cap_reached);
            let suspended = c.state == ComputerState::Suspended;
            let running = c.state == ComputerState::Running;
            let cancelling = c.cancel_at.is_some();
            let rules = [
                (Screen::Gone, c.state == ComputerState::Deleted),
                (Screen::KeptReadOnly, c.state == ComputerState::Retained),
                (Screen::PausedPayment, c.state == ComputerState::PausedPayment),
                (Screen::SettingUp, c.state == ComputerState::Provisioning),
                (Screen::PausedCap, suspended && capped),
                (Screen::Cancelling, (suspended && !capped || running) && cancelling),
                (Screen::Working, running && !cancelling),
                (Screen::Ready, suspended && !capped && !cancelling && c.last_activity_at.is_none()),
                (Screen::Asleep, suspended && !capped && !cancelling && c.last_activity_at.is_some()),
            ];
            let holding: Vec<Screen> = rules.iter().filter(|(_, holds)| *holds).map(|(screen, _)| *screen).collect();
            prop_assert_eq!(holding.len(), 1);
            prop_assert_eq!(holding[0], screen(c, known.usage.as_ref()));
        }

        /// A4: a button shows only where its action is allowed, checked against the server's
        /// own fields rather than the screen.
        #[test]
        fn buttons_show_only_where_allowed(known in any_known()) {
            let c = &known.computer;
            let capped = known.usage.as_ref().is_some_and(|usage| usage.spend_cap_reached);
            let chosen = screen(c, known.usage.as_ref());
            for action in row_actions(chosen).iter().chain(&page_actions(c, known.usage.as_ref())) {
                match action {
                    Action::RaiseCap => prop_assert!(capped && c.state == ComputerState::Suspended),
                    Action::UpdateCard => prop_assert_eq!(c.state, ComputerState::PausedPayment),
                    Action::Download => prop_assert_eq!(c.state, ComputerState::Retained),
                    Action::CancelPro => prop_assert!(c.cancel_at.is_none() && !matches!(c.state, ComputerState::Retained | ComputerState::Deleted)),
                    Action::KeepPro => prop_assert!(c.cancel_at.is_some() && !matches!(c.state, ComputerState::Retained | ComputerState::Deleted)),
                    Action::Details | Action::ChangeCap => prop_assert!(c.state != ComputerState::Deleted),
                }
            }
            // A5: an alert exactly when capped or paused for payment.
            let expected = match c.state {
                ComputerState::PausedPayment => Some(Alert::Payment),
                ComputerState::Suspended if capped => Some(Alert::Cap),
                ComputerState::Provisioning | ComputerState::Suspended | ComputerState::Running | ComputerState::Retained | ComputerState::Deleted => None,
            };
            prop_assert_eq!(alert(chosen), expected);
        }

        /// A6: whatever was known, a failed read never shows a state other than that one.
        #[test]
        fn a_failed_read_shows_only_the_last_known_state(known in proptest::option::of(any_known())) {
            let before = known.clone().map(Reading::Fresh).unwrap_or(Reading::NoComputer);
            let after = before.clone().failed();
            match (shown(&before), shown(&after)) {
                (Shown::Row { screen: was, .. }, Shown::Row { screen: now, stale, .. }) => {
                    prop_assert_eq!(was, now);
                    prop_assert!(stale);
                },
                (Shown::Nothing, Shown::Nothing | Shown::CantReach) => {},
                (was, now) => prop_assert!(false, "{:?} became {:?}", was, now),
            }
        }

        #[test]
        fn hours_never_round_up(seconds in 0i64..10_000_000) {
            let shown: f64 = hours(seconds).parse().unwrap();
            prop_assert!(shown * 3600.0 <= seconds as f64 + 1e-6);
            prop_assert!(seconds as f64 - shown * 3600.0 < 360.0);
        }
    }
}
