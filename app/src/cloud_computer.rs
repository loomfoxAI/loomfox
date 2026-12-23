//! Where the Cloud computer's state comes from: a [`CloudComputerSource`]. Two adapters:
//!
//! - [`Fixture`]: made-up computers for tests and screenshot runs (`LOOMFOX_SCREENSHOT_CLOUD`).
//! - [`Http`]: Loomfox Cloud's API, with the address and this device's token from Cloud
//!   sign-in ([`crate::cloud_account`]). Signed out, there is no source and the row stays hidden.
//!
//! What a screen shows is decided in [`loomfox_core::cloud_computer`]; nothing here decides it.
//! All of it blocks, so it runs off the UI thread.

use std::sync::{Arc, Mutex};

use loomfox_core::cloud_computer::{Computer, ComputerState, Known, Load, Usage};

/// Why a read or an action didn't go through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceError {
    /// Cloud didn't answer, or answered something this app can't read.
    Unreachable(String),
    /// Cloud said no, with a sentence that can be shown.
    Refused { code: String, message: String },
}

impl SourceError {
    pub fn message(&self) -> &str {
        match self {
            SourceError::Unreachable(message) | SourceError::Refused { message, .. } => message,
        }
    }
}

/// What a button asks Cloud to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// Sets the monthly spend cap for Cloud use, in cents.
    SetSpendCap(i64),
    /// Opens billing to change the card.
    UpdateCard,
    /// Cancels Pro at the period's end.
    CancelPro,
    /// Takes the cancel back.
    KeepPro,
    Download,
    /// Moves a company stored on Cloud back to this computer.
    MoveToComputer,
}

/// What an action left to do: nothing, or a page to open in the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    Nothing,
    Open(String),
}

pub trait CloudComputerSource: Send + Sync {
    /// The computer and this month's use; None when the account has none.
    fn read(&self) -> Result<Option<Known>, SourceError>;
    fn act(&self, act: &Act) -> Result<Done, SourceError>;
}

/// The fixture a screenshot run names (`LOOMFOX_SCREENSHOT_CLOUD`), if any.
pub fn fixture_source() -> Option<Arc<dyn CloudComputerSource>> {
    if !cfg!(feature = "screenshot") {
        return None;
    }
    let name = std::env::var("LOOMFOX_SCREENSHOT_CLOUD").ok().filter(|name| !name.is_empty())?;
    Fixture::named(&name).map(|fixture| Arc::new(fixture) as Arc<dyn CloudComputerSource>)
}

/// Loomfox Cloud at `base`, as the device holding `token`.
pub fn source_for(base: &str, token: &str) -> Arc<dyn CloudComputerSource> {
    Arc::new(Http { base: base.to_string(), token: token.to_string(), transport: Curl })
}

/// Sends one request: the status code and the body. An empty `token` sends no sign-in (the
/// sign-in steps themselves).
pub trait Transport: Send + Sync {
    fn send(&self, method: &str, url: &str, token: &str, body: Option<&str>) -> Result<(u16, String), String>;
}

/// Loomfox Cloud's API under `base` (which ends before `/v1`).
pub struct Http<T: Transport> {
    pub base: String,
    pub token: String,
    pub transport: T,
}

impl<T: Transport> Http<T> {
    fn call(&self, method: &str, path: &str, body: Option<&str>) -> Result<Option<String>, SourceError> {
        let url = format!("{}/v1{path}", self.base.trim_end_matches('/'));
        let (status, text) = self.transport.send(method, &url, &self.token, body).map_err(SourceError::Unreachable)?;
        match status {
            200..=299 => Ok(Some(text)),
            404 => Ok(None),
            _ => Err(refusal(status, &text)),
        }
    }

    fn get<V: serde::de::DeserializeOwned>(&self, path: &str) -> Result<Option<V>, SourceError> {
        self.call("GET", path, None)?.map(|text| serde_json::from_str(&text).map_err(|error| SourceError::Unreachable(error.to_string()))).transpose()
    }

    /// Opens billing (Stripe's page) to change the card or cancel.
    fn billing(&self) -> Result<Done, SourceError> {
        #[derive(serde::Deserialize)]
        struct BillingUrl {
            url: String,
        }
        let text = self.call("POST", "/billing/portal", Some("{}"))?.ok_or_else(|| SourceError::Unreachable("No billing page.".into()))?;
        let page: BillingUrl = serde_json::from_str(&text).map_err(|error| SourceError::Unreachable(error.to_string()))?;
        Ok(Done::Open(page.url))
    }
}

/// The error body every refusal has (`{"error":{"code","message"}}`); a body without one is
/// unreachable, not a refusal.
pub fn refusal(status: u16, text: &str) -> SourceError {
    #[derive(serde::Deserialize)]
    struct Body {
        error: Detail,
    }
    #[derive(serde::Deserialize)]
    struct Detail {
        code: String,
        message: String,
    }
    match serde_json::from_str::<Body>(text) {
        Ok(body) => SourceError::Refused { code: body.error.code, message: body.error.message },
        Err(_) => SourceError::Unreachable(format!("Loomfox Cloud answered {status}.")),
    }
}

impl<T: Transport> CloudComputerSource for Http<T> {
    fn read(&self) -> Result<Option<Known>, SourceError> {
        let Some(computer) = self.get::<Computer>("/cloud/computer")? else { return Ok(None) };
        let usage = self.get::<Usage>("/cloud/computer/usage")?;
        Ok(Some(Known { computer, usage }))
    }

    fn act(&self, act: &Act) -> Result<Done, SourceError> {
        match act {
            Act::SetSpendCap(cents) => {
                self.call("PUT", "/cloud", Some(&serde_json::json!({ "monthly_spend_cap_cents": cents }).to_string()))?;
                Ok(Done::Nothing)
            },
            Act::UpdateCard => self.billing(),
            Act::CancelPro => {
                self.call("POST", "/cloud/computer/cancel", Some("{}"))?;
                Ok(Done::Nothing)
            },
            Act::KeepPro => {
                self.call("POST", "/cloud/computer/cancel/undo", Some("{}"))?;
                Ok(Done::Nothing)
            },
            Act::Download => {
                #[derive(serde::Deserialize)]
                struct Link {
                    url: String,
                }
                let text = self.call("GET", "/cloud/computer/download", None)?.ok_or_else(|| SourceError::Unreachable("No download.".into()))?;
                let link: Link = serde_json::from_str(&text).map_err(|error| SourceError::Unreachable(error.to_string()))?;
                Ok(Done::Open(link.url))
            },
            Act::MoveToComputer => {
                self.call("POST", "/cloud/computer/move-company", Some("{}"))?;
                Ok(Done::Nothing)
            },
        }
    }
}

/// `curl`, with the token read from its standard input so it never shows in the process list.
pub struct Curl;

impl Transport for Curl {
    fn send(&self, method: &str, url: &str, token: &str, body: Option<&str>) -> Result<(u16, String), String> {
        use std::io::Write;
        use std::process::Stdio;
        let mut command = loomfox_core::platform::command("curl");
        command
            .args(["--silent", "--show-error", "--max-time", "15", "--request", method, "--write-out", "\n%{http_code}", "--config", "-"])
            .args(["--header", "Content-Type: application/json", "--user-agent", "loomfox"])
            .args(["--", url])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = loomfox_core::platform::spawn_detached(&mut command).map_err(|error| format!("Couldn't run curl: {error}"))?;
        // The token and the body (an email, a code) go on stdin, never on the command line.
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(curl_config(token, body).as_bytes());
        }
        let output = child.wait_with_output().map_err(|error| format!("Couldn't run curl: {error}"))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(if said.is_empty() { t!("cloud.unreachable").into_owned() } else { said });
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let (body, code) = text.rsplit_once('\n').ok_or_else(|| t!("cloud.unreachable").into_owned())?;
        Ok((code.trim().parse().map_err(|_| t!("cloud.unreachable").into_owned())?, body.to_string()))
    }
}

/// curl's config for one request: the sign-in header (when there is a token) and the body,
/// each a quoted string with `"` and `\` escaped.
fn curl_config(token: &str, body: Option<&str>) -> String {
    let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"").replace(['\n', '\r'], " ");
    let mut config = String::new();
    if !token.is_empty() {
        config.push_str(&format!("header = \"Authorization: Bearer {}\"\n", quoted(token)));
    }
    if let Some(body) = body {
        config.push_str(&format!("data = \"{}\"\n", quoted(body)));
    }
    config
}

/// Made-up computers, by name. An action changes the fixture the way Cloud would.
pub struct Fixture {
    known: Mutex<Option<Known>>,
    /// Reads fail as if Cloud were down.
    unreachable: bool,
}

impl Fixture {
    /// The fixtures: `setup`, `ready`, `asleep`, `working`, `idle` (awake, no bot at work), `usage` (past the included hours),
    /// `capped`, `payment`, `cancelling`, `kept`, `gone`, `none`, and `unreachable` (Cloud down
    /// after reading `working`).
    pub fn named(name: &str) -> Option<Fixture> {
        // Awake for 18 minutes, as of now.
        let awake = loomfox_core::time::rfc3339(std::time::SystemTime::now() - std::time::Duration::from_secs(18 * 60));
        let computer = |state| Computer {
            id: "cc_1".into(),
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
            created_at: "2026-12-01T09:00:00Z".into(),
            cancel_at: None,
            period_end: Some("2027-01-23T00:00:00Z".into()),
            plan_price_cents: Some(2_900),
            enrolled: true,
            disk_used_gb: Some(14.0),
            load: None,
        };
        // CPU and memory as the machine reports them while a bot works; stale once it stops.
        let load = |stale| Some(Load { cpu_percent: Some(34.0), memory_used_mb: Some(3360), memory_total_mb: Some(8192), measured_at: awake.clone(), stale });
        let usage = |tenths: i64, capped: bool| {
            let active = tenths * 360;
            let overage = (active - 108_000).max(0);
            Usage {
                period_start: "2026-12-01T00:00:00Z".into(),
                period_end: "2027-01-01T00:00:00Z".into(),
                active_seconds: active,
                included_seconds: 108_000,
                overage_seconds: overage,
                // As the server sends it: 40 cents an hour, rounded up to a cent.
                overage_cents: (overage * 40 + 3599) / 3600,
                overage_cents_per_hour: 40,
                monthly_spend_cap_cents: 2_000,
                spend_cap_reached: capped,
            }
        };
        let known = |computer: Computer, usage: Usage| Some(Known { computer, usage: Some(usage) });
        let (known, unreachable) = match name {
            "setup" => (
                known(Computer { last_activity_at: None, disk_used_gb: Some(0.0), ..computer(ComputerState::Provisioning) }, usage(0, false)),
                false,
            ),
            "ready" => (
                known(Computer { last_activity_at: None, disk_used_gb: Some(1.0), ..computer(ComputerState::Suspended) }, usage(0, false)),
                false,
            ),
            "asleep" => (known(computer(ComputerState::Suspended), usage(120, false)), false),
            "working" => (
                known(Computer { awake_since: Some(awake.clone()), load: load(false), ..computer(ComputerState::Running) }, usage(123, false)),
                false,
            ),
            "idle" => (
                known(Computer { awake_since: Some(awake.clone()), load: load(true), ..computer(ComputerState::Running) }, usage(123, false)),
                false,
            ),
            "usage" => (known(computer(ComputerState::Suspended), usage(365, false)), false),
            "capped" => (known(computer(ComputerState::Suspended), usage(800, true)), false),
            "payment" => (
                known(Computer { pause_reason: Some("payment".into()), ..computer(ComputerState::PausedPayment) }, usage(120, false)),
                false,
            ),
            "cancelling" => (known(Computer { cancel_at: Some("2027-01-23T00:00:00Z".into()), ..computer(ComputerState::Suspended) }, usage(120, false)), false),
            "kept" => (
                known(
                    Computer { delete_after: Some("2027-02-22T00:00:00Z".into()), period_end: None, ..computer(ComputerState::Retained) },
                    usage(0, false),
                ),
                false,
            ),
            "gone" => (known(computer(ComputerState::Deleted), usage(0, false)), false),
            "none" => (None, false),
            "unreachable" => (known(Computer { awake_since: Some(awake.clone()), load: load(false), ..computer(ComputerState::Running) }, usage(123, false)), true),
            _ => return None,
        };
        Some(Fixture { known: Mutex::new(known), unreachable })
    }
}

impl CloudComputerSource for Fixture {
    fn read(&self) -> Result<Option<Known>, SourceError> {
        if self.unreachable {
            return Err(SourceError::Unreachable(t!("cloud.unreachable").into_owned()));
        }
        Ok(self.known.lock().map_err(|_| SourceError::Unreachable("locked".into()))?.clone())
    }

    fn act(&self, act: &Act) -> Result<Done, SourceError> {
        let mut known = self.known.lock().map_err(|_| SourceError::Unreachable("locked".into()))?;
        let Some(known) = known.as_mut() else { return Err(SourceError::Refused { code: "not_found".into(), message: "No Cloud computer.".into() }) };
        match act {
            Act::SetSpendCap(cents) => {
                if let Some(usage) = known.usage.as_mut() {
                    usage.monthly_spend_cap_cents = *cents;
                    usage.spend_cap_reached = usage.overage_cents >= *cents;
                }
            },
            Act::UpdateCard => {
                known.computer.state = ComputerState::Suspended;
                known.computer.pause_reason = None;
            },
            Act::CancelPro => known.computer.cancel_at = known.computer.period_end.clone(),
            Act::KeepPro => known.computer.cancel_at = None,
            Act::Download | Act::MoveToComputer => {},
        }
        Ok(Done::Nothing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loomfox_core::cloud_computer::{Alert, Screen, alert, screen};

    /// Answers each request from a list, and keeps what was asked.
    struct Canned {
        answers: Mutex<Vec<Result<(u16, String), String>>>,
        asked: Mutex<Vec<String>>,
    }

    impl Transport for Canned {
        fn send(&self, method: &str, url: &str, _token: &str, body: Option<&str>) -> Result<(u16, String), String> {
            self.asked.lock().unwrap().push(format!("{method} {url} {}", body.unwrap_or("")));
            self.answers.lock().unwrap().remove(0)
        }
    }

    fn http(answers: Vec<Result<(u16, String), String>>) -> Http<Canned> {
        Http { base: "https://cloud.example/".into(), token: "t".into(), transport: Canned { answers: Mutex::new(answers), asked: Mutex::new(Vec::new()) } }
    }

    const COMPUTER: &str = r#"{"id":"c","state":"suspended","size":"standard","cpus":4,"memory_mb":8192,"disk_gb":20,"max_disk_gb":50,
        "region":"nrt","device_id":"d","pause_reason":null,"awake_since":null,"last_activity_at":"2026-12-23T05:20:00Z",
        "delete_after":null,"created_at":"2026-12-01T00:00:00Z"}"#;
    const USAGE: &str = r#"{"period_start":"2026-12-01T00:00:00Z","period_end":"2027-01-01T00:00:00Z","active_seconds":288000,
        "included_seconds":108000,"overage_seconds":180000,"overage_cents":2000,"overage_cents_per_hour":40,
        "monthly_spend_cap_cents":2000,"spend_cap_reached":true}"#;

    #[test]
    fn curl_gets_the_token_and_body_quoted_and_no_header_without_a_token() {
        assert_eq!(curl_config("", Some(r#"{"email":"a@b.c"}"#)), "data = \"{\\\"email\\\":\\\"a@b.c\\\"}\"\n");
        assert_eq!(curl_config("lfx_t", None), "header = \"Authorization: Bearer lfx_t\"\n");
        assert!(!curl_config("", None).contains("Authorization"));
    }

    #[test]
    fn http_reads_the_computer_and_its_month() {
        let source = http(vec![Ok((200, COMPUTER.into())), Ok((200, USAGE.into()))]);
        let known = source.read().unwrap().unwrap();
        assert_eq!(screen(&known.computer, known.usage.as_ref()), Screen::PausedCap);
        let asked = source.transport.asked.lock().unwrap().clone();
        assert_eq!(asked, ["GET https://cloud.example/v1/cloud/computer ", "GET https://cloud.example/v1/cloud/computer/usage "]);
    }

    #[test]
    fn a_taken_back_sign_in_is_a_refusal_the_page_reads_as_signed_out() {
        let source = http(vec![Ok((401, r#"{"error":{"code":"unauthorized","message":"Sign in again to continue."}}"#.into()))]);
        assert!(matches!(source.read(), Err(SourceError::Refused { code, .. }) if code == "unauthorized"));
    }

    #[test]
    fn http_reads_no_computer_as_none_not_as_unreachable() {
        let source = http(vec![Ok((404, r#"{"error":{"code":"not_found","message":"This account has no Cloud computer."}}"#.into()))]);
        assert_eq!(source.read(), Ok(None));
    }

    #[test]
    fn http_keeps_clouds_reason_and_tells_a_dead_line_apart() {
        let refused = http(vec![Ok((402, r#"{"error":{"code":"spend_cap_reached","message":"Raise the cap."}}"#.into()))]);
        assert_eq!(refused.act(&Act::Download), Err(SourceError::Refused { code: "spend_cap_reached".into(), message: "Raise the cap.".into() }));
        let down = http(vec![Ok((502, "<html>Bad gateway</html>".into()))]);
        assert!(matches!(down.read(), Err(SourceError::Unreachable(_))));
        let offline = http(vec![Err("Could not resolve host".into())]);
        assert!(matches!(offline.read(), Err(SourceError::Unreachable(_))));
        // A state this app doesn't know reads as unreachable, so the last known state stays.
        let unknown = http(vec![Ok((200, COMPUTER.replace("suspended", "hibernating")))]);
        assert!(matches!(unknown.read(), Err(SourceError::Unreachable(_))));
    }

    #[test]
    fn raising_the_cap_sends_cents() {
        let source = http(vec![Ok((200, "{}".into()))]);
        assert_eq!(source.act(&Act::SetSpendCap(5_000)), Ok(Done::Nothing));
        assert_eq!(source.transport.asked.lock().unwrap()[0], r#"PUT https://cloud.example/v1/cloud {"monthly_spend_cap_cents":5000}"#);
    }

    #[test]
    fn update_card_opens_billing() {
        let source = http(vec![Ok((200, r#"{"url":"https://billing.example/p"}"#.into()))]);
        assert_eq!(source.act(&Act::UpdateCard), Ok(Done::Open("https://billing.example/p".into())));
    }

    #[test]
    fn cancel_keep_and_move_use_their_routes() {
        let source = http(vec![Ok((200, "{}".into())), Ok((200, "{}".into())), Ok((501, r#"{"error":{"code":"move_company_not_ready","message":"Not yet."}}"#.into()))]);
        assert_eq!(source.act(&Act::CancelPro), Ok(Done::Nothing));
        assert_eq!(source.act(&Act::KeepPro), Ok(Done::Nothing));
        assert_eq!(source.act(&Act::MoveToComputer), Err(SourceError::Refused { code: "move_company_not_ready".into(), message: "Not yet.".into() }));
        let asked = source.transport.asked.lock().unwrap();
        assert_eq!(asked[0], "POST https://cloud.example/v1/cloud/computer/cancel {}");
        assert_eq!(asked[1], "POST https://cloud.example/v1/cloud/computer/cancel/undo {}");
        assert_eq!(asked[2], "POST https://cloud.example/v1/cloud/computer/move-company {}");
    }

    #[test]
    fn every_fixture_reads_and_shows_its_screen() {
        let cases = [
            ("setup", Some(Screen::SettingUp)),
            ("ready", Some(Screen::Ready)),
            ("asleep", Some(Screen::Asleep)),
            ("working", Some(Screen::Working)),
            ("idle", Some(Screen::Working)),
            ("usage", Some(Screen::Asleep)),
            ("capped", Some(Screen::PausedCap)),
            ("payment", Some(Screen::PausedPayment)),
            ("cancelling", Some(Screen::Cancelling)),
            ("kept", Some(Screen::KeptReadOnly)),
            ("gone", Some(Screen::Gone)),
            ("none", None),
        ];
        for (name, expected) in cases {
            let known = Fixture::named(name).unwrap().read().unwrap();
            assert_eq!(known.map(|known| screen(&known.computer, known.usage.as_ref())), expected, "{name}");
        }
        assert!(Fixture::named("unreachable").unwrap().read().is_err());
        assert!(Fixture::named("nonsense").is_none());
    }

    // A5: the alert clears once it is resolved.
    #[test]
    fn raising_the_cap_or_updating_the_card_clears_the_alert() {
        let alert_of = |fixture: &Fixture| {
            let known = fixture.read().unwrap().unwrap();
            alert(screen(&known.computer, known.usage.as_ref()))
        };
        let capped = Fixture::named("capped").unwrap();
        assert_eq!(alert_of(&capped), Some(Alert::Cap));
        capped.act(&Act::SetSpendCap(10_000)).unwrap();
        assert_eq!(alert_of(&capped), None);
        let payment = Fixture::named("payment").unwrap();
        assert_eq!(alert_of(&payment), Some(Alert::Payment));
        payment.act(&Act::UpdateCard).unwrap();
        assert_eq!(alert_of(&payment), None);
    }

    // A3: what the server sends is what is shown.
    #[test]
    fn the_fixture_money_is_the_servers_rounding() {
        let known = Fixture::named("usage").unwrap().read().unwrap().unwrap();
        let usage = known.usage.unwrap();
        assert_eq!((loomfox_core::cloud_computer::hours(usage.active_seconds), loomfox_core::cloud_computer::dollars(usage.overage_cents)), ("36.5".into(), "$2.60".into()));
    }
}
