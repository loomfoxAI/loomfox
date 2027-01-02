//! What came of asking a bot to draw ([`super::records::Ask`]): worked out each time from the
//! design's versions and the bot's run, never written, so it is the same after a restart.
//!
//! An ask is done once every version it asked for came. Until then it is drawing while the run
//! that has it is going and its turn on your message hasn't ended; it stopped when that run
//! ended, or the turn ended, with versions missing. A run whose agent never says its turn ended
//! still stops: after [`QUIET_SECS`] with no new version it reads as gone quiet.

use super::Design;
use super::records::{Ask, Sent};
use crate::Company;

/// With no new version for this long, a drawing ask has gone quiet (it stopped).
pub const QUIET_SECS: u64 = 15 * 60;
/// An ask never marked sent for this long (the app quit while sending it) wasn't sent.
const SENDING_SECS: u64 = 2 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Being sent now.
    Sending,
    /// Waiting for your OK on the bot's folder, in Needs you.
    Held,
    /// The bot is on it: `done` of `wanted` versions came.
    Drawing { done: usize, wanted: usize },
    /// Every version asked for came.
    Done,
    /// The bot stopped with `done` of `wanted` versions.
    Stopped { done: usize, wanted: usize, why: Stop },
    /// It never got to the bot: why.
    NotStarted(String),
}

/// Why a drawing ask stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Its run, or its turn on your message, ended.
    Ended,
    /// Nothing came for [`QUIET_SECS`].
    Quiet,
    /// You chose Not now on the bot's folder.
    SetAside,
}

impl State {
    /// Whether more may still come of it.
    pub fn live(&self) -> bool {
        matches!(self, State::Sending | State::Held | State::Drawing { .. })
    }
}

/// The versions on `page` made since `ask` was, finished or still being drawn.
pub fn new_versions<'a>(design: &'a Design, ask: &Ask, page: &str) -> Vec<&'a super::Version> {
    let Some(page) = design.page(page) else { return Vec::new() };
    let new = ask.new_on(&page.id, page.versions.iter().map(|version| version.id.as_str()));
    page.versions.iter().filter(|version| new.contains(&version.id.as_str())).collect()
}

/// How many of the versions `ask` wanted on `page` came: finished since (saved, or failed with
/// a reason), at most the number asked for.
pub fn came(design: &Design, ask: &Ask, page: &str) -> usize {
    new_versions(design, ask, page).iter().filter(|version| version.state != super::VersionState::Drawing).count().min(ask.count as usize)
}

/// What came of `ask` on `design` in `company`, at `now` (seconds since the epoch).
pub fn state(company: &Company, design: &Design, ask: &Ask, now: u64) -> State {
    let wanted = ask.pages.len() * ask.count as usize;
    // Versions that came since: finished ones (saved, or failed with a reason), at most the
    // number asked for on each page, and when the newest of them was made.
    let done: usize = ask.pages.iter().map(|asked| came(design, ask, &asked.page)).sum();
    let mut newest = crate::time::parse_rfc3339(&ask.at).unwrap_or(now);
    for asked in &ask.pages {
        for version in new_versions(design, ask, &asked.page) {
            newest = newest.max(crate::time::parse_rfc3339(&version.created).unwrap_or(0));
        }
    }
    if done >= wanted {
        return State::Done;
    }
    let asked_at = crate::time::parse_rfc3339(&ask.at).unwrap_or(now);
    let stopped = |why| State::Stopped { done, wanted, why };
    let (run, message) = match &ask.sent {
        None if now.saturating_sub(asked_at) > SENDING_SECS => return State::NotStarted("It wasn't sent.".into()),
        None => return State::Sending,
        Some(Sent::Failed { why }) => return State::NotStarted(why.clone()),
        Some(Sent::Run { run, message }) => (*run, message.as_deref()),
        Some(Sent::Held { message }) => {
            // A request a wider grant covers since waits on nothing.
            let items: Vec<_> = crate::approval::list(&company.path).into_iter().filter(|item| !crate::approval::covered(company, item)).collect();
            match crate::workflow_chat::held_by(&company.path, &ask.bot, &items) {
                Some(item) if item.status == crate::approval::Status::Declined => return stopped(Stop::SetAside),
                Some(_) => return State::Held,
                None => {},
            }
            // Allowed: the run Allow started with it, if it started after this was asked.
            let allowed = crate::workflow_chat::allowed_run(&company.path, &ask.bot)
                .filter(|n| crate::dispatch::get(company, *n).and_then(|run| crate::time::parse_rfc3339(&run.started)).is_some_and(|started| started >= asked_at));
            match allowed {
                Some(run) => (run, message.as_deref()),
                None => return stopped(Stop::Ended),
            }
        },
    };
    // A run that started after the ask (one Allow started later) counts from its start.
    if let Some(started) = crate::dispatch::get(company, run).and_then(|found| crate::time::parse_rfc3339(&found.started)) {
        newest = newest.max(started);
    }
    if !run_on(company, run, message) {
        stopped(Stop::Ended)
    } else if now.saturating_sub(newest) > QUIET_SECS {
        stopped(Stop::Quiet)
    } else {
        State::Drawing { done, wanted }
    }
}

/// Whether bot run `run` is still on your message `message` (its key in the DM): the run is
/// there and hasn't ended, and its turn on that message isn't over. The same run and turn
/// records the chat's Working line reads.
pub fn run_on(company: &Company, run: u32, message: Option<&str>) -> bool {
    match crate::dispatch::get(company, run) {
        None => false,
        Some(found) if found.ended.is_some() => false,
        Some(found) => !message.is_some_and(|message| {
            crate::turn::read(&company.path, run).is_some_and(|turn| turn.message.as_deref().is_some_and(|given| crate::turn::covers(given, message)) && turn.over(&found.session_file))
        }),
    }
}

/// Whether a comment or reply of yours sent to a bot as `sent`, at `at` (seconds since the
/// epoch), still has that bot on it at `now`: being sent, or its run still on your message.
/// Waiting for your OK isn't being on it. A run that never says its turn ended reads as done
/// after [`QUIET_SECS`], so nothing shown from this waits forever.
pub fn delivery_live(company: &Company, sent: Option<&Sent>, at: u64, now: u64) -> bool {
    match sent {
        None => now.saturating_sub(at) <= SENDING_SECS,
        Some(Sent::Run { run, message }) => {
            let started = crate::dispatch::get(company, *run).and_then(|found| crate::time::parse_rfc3339(&found.started)).unwrap_or(at);
            run_on(company, *run, message.as_deref()) && now.saturating_sub(at.max(started)) <= QUIET_SECS
        },
        Some(Sent::Held { .. } | Sent::Failed { .. }) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::records::{self, NewAsk};
    use crate::design::{self, Author, Draft, Target};
    use crate::fox::{GOD, NewFox, create_fox};

    /// `globes/me/companies/co` with a folder project, Fern, and a design with one page.
    fn company() -> (tempfile::TempDir, Company, Design) {
        let dir = tempfile::tempdir().unwrap();
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let path = dir.path().join("globes/me/companies/co");
        std::fs::create_dir_all(path.join("projects/shop/sessions")).unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        std::fs::write(path.join("projects/shop/project.toml"), "name = \"Shop\"\nkind = \"folder\"\n").unwrap();
        create_fox(&path, &NewFox { id: "fern".into(), name: "Fern".into(), reports_to: GOD.into(), ..NewFox::default() }).unwrap();
        let company = Company::open(&path).unwrap();
        let new = design::NewDesign { name: design::UNTITLED.into(), project: "shop".into(), created_from: None, first_page: Some("Prices".into()) };
        let made = design::create(&company.path, new).unwrap();
        (dir, company, made)
    }

    fn ask(company: &Company, design: &Design, count: u32) -> Ask {
        records::ask(&company.path, design, NewAsk { bot: "fern".into(), text: "A pricing page".into(), pages: vec!["prices".into()], count, based_on: None }).unwrap()
    }

    /// A run of Fern's, given your message `message`, its session file started.
    fn run(company: &Company, message: &str) -> crate::dispatch::Run {
        let project = company.projects().into_iter().find(|project| project.id == "shop").unwrap();
        let file = project.sessions_dir().join("2026-12-29-000000-s1.jsonl");
        std::fs::write(&file, format!("{{\"ts\":\"{}\",\"event\":\"start\",\"agent\":\"claude\",\"fox\":\"fern\"}}\n", crate::time::now())).unwrap();
        let new = crate::dispatch::NewRun {
            project: &project,
            task: None,
            worker: Some("fern".into()),
            by: None,
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: "s1".into(),
            session_file: file,
        };
        let run = crate::dispatch::start(&company.path, new).unwrap();
        crate::turn::begin(&company.path, &run, None, Some(message.into()));
        run
    }

    fn save(company: &Company, design: &Design) {
        let draft = Draft { target: Target::Next, html: "<h1>Plans</h1>", assets: None, title: None, author: Author::Bot("fern".into()) };
        design::save_version(&company.path, &design.id, "prices", draft).unwrap();
    }

    fn state_now(company: &Company, id: &str) -> State {
        let design = design::open(&company.path, id).unwrap();
        let ask = records::read(&company.path, &design).asks.pop().unwrap();
        state(company, &design, &ask, crate::time::now_secs())
    }

    /// Words about one layer draw one new version from that version, which stays as it was;
    /// an unknown layer is refused, and a picked version may be drawn from.
    #[test]
    fn words_about_a_layer_draw_a_new_version_from_it() {
        let (_dir, company, made) = company();
        save(&company, &made);
        let made = design::open(&company.path, &made.id).unwrap();
        let before = design::read_html(made.page("prices").unwrap().version("a").unwrap()).unwrap();
        let layer = design::layers(made.page("prices").unwrap().version("a").unwrap()).remove(0).id;
        let about = |layer: &str| NewAsk { bot: "fern".into(), text: "Bigger".into(), pages: vec!["prices".into()], count: 3, based_on: Some(("a".into(), layer.into())) };
        assert!(records::ask(&company.path, &made, about("nope")).is_err());
        records::pick(&company.path, &made, "prices", "a", Author::Person("you".into()), None).unwrap();
        let asked = records::ask(&company.path, &made, about(&layer)).unwrap();
        assert_eq!((asked.count, asked.based_on.as_ref().map(|from| from.version.as_str())), (1, Some("a")));
        let message = design::ask_message(&made, &asked);
        assert!(message.contains(&format!("data-lf-id=\"{layer}\"")) && message.contains("loomfox design draw") && !message.contains("--frame a "), "{message}");
        let run = run(&company, "t#1");
        records::sent(&company.path, &made, &asked.id, Sent::Run { run: run.n, message: Some("t#1".into()) }).unwrap();
        assert_eq!(state_now(&company, &made.id), State::Drawing { done: 0, wanted: 1 });
        let draft = Draft { target: Target::Next, html: "<h1>Plans, bigger</h1>", assets: None, title: None, author: Author::Bot("fern".into()) };
        let saved = design::save_version(&company.path, &made.id, "prices", draft).unwrap();
        assert_eq!(state_now(&company, &made.id), State::Done);
        let made = design::open(&company.path, &made.id).unwrap();
        assert_eq!(new_versions(&made, &asked, "prices").iter().map(|version| version.id.clone()).collect::<Vec<_>>(), [saved.version.id]);
        assert_eq!(design::read_html(made.page("prices").unwrap().version("a").unwrap()).unwrap(), before, "A stays as it was");
    }

    /// Sent to a run that is going: drawing until the versions come, done once they all have.
    #[test]
    fn an_ask_draws_until_every_version_came() {
        let (_dir, company, made) = company();
        let asked = ask(&company, &made, 2);
        assert_eq!(state_now(&company, &made.id), State::Sending);
        let run = run(&company, "t#1");
        records::sent(&company.path, &made, &asked.id, Sent::Run { run: run.n, message: Some("t#1".into()) }).unwrap();
        assert_eq!(state_now(&company, &made.id), State::Drawing { done: 0, wanted: 2 });
        // A version being drawn isn't one that came.
        design::start_version(&company.path, &made.id, "prices", None, Author::Bot("fern".into())).unwrap();
        assert_eq!(state_now(&company, &made.id), State::Drawing { done: 0, wanted: 2 });
        let draft = Draft { target: Target::Existing("a".into()), html: "<h1>Plans</h1>", assets: None, title: None, author: Author::Bot("fern".into()) };
        design::save_version(&company.path, &made.id, "prices", draft).unwrap();
        assert_eq!(state_now(&company, &made.id), State::Drawing { done: 1, wanted: 2 });
        save(&company, &made);
        assert_eq!(state_now(&company, &made.id), State::Done);
    }

    /// The bot's DM session stays open after its turn: the turn on your message ending with a
    /// version missing stops the ask, as does the run ending. A turn on an earlier message doesn't.
    #[test]
    fn an_ask_stops_when_its_turn_or_run_ends_short() {
        let (_dir, company, made) = company();
        let asked = ask(&company, &made, 2);
        let run = run(&company, "t#1");
        records::sent(&company.path, &made, &asked.id, Sent::Run { run: run.n, message: Some("t#2".into()) }).unwrap();
        save(&company, &made);
        let idle = format!("{{\"ts\":\"{}\",\"event\":\"status\",\"status\":\"idle\"}}\n", crate::time::now());
        let mut session = std::fs::read_to_string(&run.session_file).unwrap();
        session.push_str(&idle);
        std::fs::write(&run.session_file, &session).unwrap();
        assert_eq!(state_now(&company, &made.id), State::Drawing { done: 1, wanted: 2 }, "the turn that ended was on an earlier message");
        // Your message handed to the open session as mail: its next turn is on it.
        let mail: crate::mail::Mail = serde_json::from_value(serde_json::json!({
            "id": "m1", "from": GOD, "from_name": "You", "to": format!("dispatch:{}", run.n), "type": "message", "about": "dm@t#2", "at": crate::time::now(),
        }))
        .unwrap();
        crate::turn::handed(&company.path, &run, &[mail]);
        assert_eq!(state_now(&company, &made.id), State::Drawing { done: 1, wanted: 2 });
        session.push_str(&idle);
        std::fs::write(&run.session_file, &session).unwrap();
        assert_eq!(state_now(&company, &made.id), State::Stopped { done: 1, wanted: 2, why: Stop::Ended });

        let (_other, company, made) = self::company();
        let asked = ask(&company, &made, 1);
        let mut run = self::run(&company, "t#1");
        records::sent(&company.path, &made, &asked.id, Sent::Run { run: run.n, message: Some("t#1".into()) }).unwrap();
        run.ended = Some(crate::time::now());
        crate::dispatch::save(&run).unwrap();
        assert_eq!(state_now(&company, &made.id), State::Stopped { done: 0, wanted: 1, why: Stop::Ended });
        // A run that is gone too.
        records::sent(&company.path, &made, &asked.id, Sent::Run { run: 99, message: None }).unwrap();
        assert_eq!(state_now(&company, &made.id), State::Stopped { done: 0, wanted: 1, why: Stop::Ended });
    }

    /// A comment sent to a bot is being worked on while it is being sent and while the run that
    /// has it is on your message; not once that run ends, nor while it waits for your OK, nor
    /// after going quiet.
    #[test]
    fn a_comment_is_live_only_while_its_run_is_on_it() {
        let (_dir, company, _made) = company();
        let now = crate::time::now_secs();
        assert!(delivery_live(&company, None, now, now), "being sent");
        assert!(!delivery_live(&company, None, now, now + SENDING_SECS + 1), "never sent");
        assert!(!delivery_live(&company, Some(&Sent::Held { message: None }), now, now));
        assert!(!delivery_live(&company, Some(&Sent::Failed { why: "x".into() }), now, now));
        let mut run = run(&company, "t#1");
        let sent = Sent::Run { run: run.n, message: Some("t#1".into()) };
        assert!(delivery_live(&company, Some(&sent), now, now));
        assert!(!delivery_live(&company, Some(&sent), now, now + QUIET_SECS + 5), "gone quiet");
        run.ended = Some(crate::time::now());
        crate::dispatch::save(&run).unwrap();
        assert!(!delivery_live(&company, Some(&sent), now, now), "its run ended");
        assert!(!delivery_live(&company, Some(&Sent::Run { run: 99, message: None }), now, now), "no such run");
    }

    /// A run that never says its turn ended still stops: quiet for long enough.
    #[test]
    fn a_quiet_ask_stops() {
        let (_dir, company, made) = company();
        let asked = ask(&company, &made, 1);
        let run = run(&company, "t#1");
        records::sent(&company.path, &made, &asked.id, Sent::Run { run: run.n, message: Some("t#1".into()) }).unwrap();
        let design = design::open(&company.path, &made.id).unwrap();
        let ask = records::read(&company.path, &design).asks.pop().unwrap();
        let later = crate::time::now_secs() + QUIET_SECS + 1;
        assert_eq!(state(&company, &design, &ask, later), State::Stopped { done: 0, wanted: 1, why: Stop::Quiet });
    }

    /// Held for your OK, then allowed long after it was asked: the run Allow started is drawing
    /// (counted from its start, not the ask), and once it ends short, stopped.
    #[test]
    fn a_held_ask_draws_once_allowed_even_much_later() {
        let (_dir, company, made) = company();
        let asked = ask(&company, &made, 1);
        records::sent(&company.path, &made, &asked.id, Sent::Held { message: Some("t#1".into()) }).unwrap();
        // Nothing open in Needs you and no run allowed: what held it is gone.
        assert_eq!(state_now(&company, &made.id), State::Stopped { done: 0, wanted: 1, why: Stop::Ended });
        let run = run(&company, "t#1");
        crate::workflow_chat::note_allowed_run(&company.path, "fern", run.n).unwrap();
        let design = design::open(&company.path, &made.id).unwrap();
        let mut ask = records::read(&company.path, &design).asks.pop().unwrap();
        // Asked an hour before the run started.
        ask.at = crate::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(crate::time::now_secs() - 3600));
        assert_eq!(state(&company, &design, &ask, crate::time::now_secs()), State::Drawing { done: 0, wanted: 1 });
        let mut ended = run;
        ended.ended = Some(crate::time::now());
        crate::dispatch::save(&ended).unwrap();
        assert_eq!(state(&company, &design, &ask, crate::time::now_secs()), State::Stopped { done: 0, wanted: 1, why: Stop::Ended });
    }

    /// One that never got to the bot says why; one left unsent says it wasn't sent.
    #[test]
    fn an_ask_that_never_started_says_why() {
        let (_dir, company, made) = company();
        let asked = ask(&company, &made, 1);
        let design = design::open(&company.path, &made.id).unwrap();
        let unsent = records::read(&company.path, &design).asks.pop().unwrap();
        assert_eq!(state(&company, &design, &unsent, crate::time::now_secs() + 3600), State::NotStarted("It wasn't sent.".into()));
        records::sent(&company.path, &made, &asked.id, Sent::Failed { why: "Fern is paused".into() }).unwrap();
        assert_eq!(state_now(&company, &made.id), State::NotStarted("Fern is paused".into()));
        assert!(!state_now(&company, &made.id).live());
    }

    /// The message names the design and pages by id, the count, and how to save; an untitled
    /// design is to be named.
    #[test]
    fn the_message_says_what_to_draw_and_how_to_save_it() {
        let (_dir, company, made) = company();
        let asked = ask(&company, &made, 3);
        let text = design::ask_message(&made, &asked);
        assert!(text.starts_with("A pricing page\n\n"), "{text}");
        assert!(text.contains("design untitled-design, page prices, 3 new frames"), "{text}");
        assert!(text.contains("loomfox design save untitled-design --page prices --frame F --file FILE"), "{text}");
        assert!(text.contains("loomfox design rename untitled-design"), "{text}");
        let named = design::rename(&company.path, &made.id, "Studio pricing").unwrap();
        assert_eq!((named.id.as_str(), named.name.as_str()), ("untitled-design", "Studio pricing"));
        assert!(!design::ask_message(&named, &asked).contains("rename"));
        assert!(design::rename(&company.path, &made.id, " ").is_err());
        assert!(design::rename(&company.path, &made.id, "two\nlines").is_err());
    }
}
