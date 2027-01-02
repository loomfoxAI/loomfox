use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{px, Modifiers, TestAppContext, VisualTestContext};
use loomfox_core::design::records::{self, Comment, NewAsk, NewComment, Sent};
use loomfox_core::design::{self, Author, Draft, Target, VersionState};

use super::{card_facts, card_when, drawn_by};
use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::organisms::design_canvas::{CanvasEvent, Frame, FrameState, SelectNew, Selection};
use crate::shell::templates::companies::Page;

/// A company with a project and a bot, its records kept in the scratch folder on this thread.
fn root() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
    loomfox_core::channel::vouch_on_this_thread();
    let root = dir.path().join("loomfox");
    let company = root.join("globes/demo/companies/kitsune");
    std::fs::create_dir_all(company.join("projects/booking")).unwrap();
    std::fs::write(company.join("projects/booking/project.toml"), "name = \"Booking\"\nkind = \"folder\"\n").unwrap();
    std::fs::create_dir_all(company.join("foxes/fern/memories")).unwrap();
    std::fs::write(company.join("foxes/fern/fox.toml"), "name = \"Fern\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n").unwrap();
    std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
    std::fs::write(company.join("company.toml"), "name = \"Kitsune Studio\"\n").unwrap();
    (dir, root, company)
}

fn save(company: &Path, design: &str, page: &str, html: &str, title: &str) {
    let draft = Draft { target: Target::Next, html, assets: None, title: Some(title.into()), author: Author::Bot("fern".into()) };
    design::save_version(company, design, page, draft).unwrap();
}

/// Booking form: Pick a time with A and B, Your details with A and a comment, Done with one
/// being drawn and one that failed.
fn booking(company: &Path) {
    let new = design::NewDesign { name: "Booking form".into(), project: "booking".into(), created_from: None, first_page: Some("Pick a time".into()) };
    design::create(company, new).unwrap();
    save(company, "booking-form", "pick-a-time", "<h1>When suits you?</h1><button>Book 10:30</button>", "Calmer, two columns");
    save(company, "booking-form", "pick-a-time", "<h1>Pick a time</h1><input placeholder=\"Email\">", "Two steps");
    design::add_page(company, "booking-form", "Your details").unwrap();
    save(company, "booking-form", "your-details", "<h2>Your details</h2><label>Email</label><input>", "Short form");
    design::add_page(company, "booking-form", "Done").unwrap();
    design::start_version(company, "booking-form", "done", Some("Big tick".into()), Author::Bot("fern".into())).unwrap();
    design::start_version(company, "booking-form", "done", None, Author::Bot("fern".into())).unwrap();
    design::set_state(company, "booking-form", "done", "b", VersionState::Failed, Some("No brief for this page".into())).unwrap();
    let found = design::open(company, "booking-form").unwrap();
    let layer = design::layers(found.page("your-details").unwrap().version("a").unwrap()).into_iter().find(|layer| layer.tag == "label").unwrap().id;
    let comment = NewComment {
        page: "your-details".into(),
        version: "a".into(),
        anchor: Some(records::Anchor::Layer { layer }),
        author: Author::Person(loomfox_core::fox::GOD.into()),
        text: "Make the email field bigger".into(),
        to: vec!["fern".into()],
    };
    let made = records::comment(company, &found, comment).unwrap();
    records::reply(company, &found, &made.id, Author::Bot("fern".into()), "Done in A", Vec::new()).unwrap();
}

fn open(cx: &mut TestAppContext, root: PathBuf) -> (gpui::Entity<Shell>, &mut VisualTestContext) {
    cx.update(crate::tokens::theme::init);
    let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
    shell.update_in(cx, |shell, window, cx| {
        shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
        shell.go(Page::Designs, cx);
    });
    cx.run_until_parked();
    (shell, cx)
}

fn click(cx: &mut VisualTestContext, name: &'static str) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let bounds = cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is shown"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}

fn shown(cx: &mut VisualTestContext, name: &'static str) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(name).is_some()
}

/// The canvas's frames as the page draws them now.
fn frames(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Vec<Frame> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).scene().frames.clone())
}

/// The frames' ids and states.
fn states(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Vec<(String, FrameState)> {
    frames(shell, cx).into_iter().map(|frame| (frame.id, frame.state)).collect()
}

fn ids(list: &[(&str, FrameState)]) -> Vec<(String, FrameState)> {
    list.iter().map(|(id, state)| (id.to_string(), *state)).collect()
}

/// As if `layer` of `version` were clicked on the canvas.
fn select(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext, version: &str, layer: &str) {
    let selection = Selection { version: version.into(), layer: layer.into() };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&CanvasEvent::Selected(Some(selection)), cx));
    cx.run_until_parked();
}

fn page(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Page {
    shell.read_with(cx, |shell, _| shell.co.page.clone())
}

/// What sending asks does in these tests (there is no host): `sent` says how it went; each
/// message is kept, with whom it was for.
fn deliver_as(sent: impl Fn(&Path) -> Sent + 'static) -> Rc<RefCell<Vec<(String, String)>>> {
    let messages: Rc<RefCell<Vec<(String, String)>>> = Rc::default();
    let kept = messages.clone();
    super::prompt::DELIVER.with(|deliver| {
        *deliver.borrow_mut() = Some(Rc::new(move |company: &Path, bot: &str, message: &str| {
            kept.borrow_mut().push((bot.to_string(), message.to_string()));
            sent(company)
        }))
    });
    messages
}

/// A run of Fern's on Booking that is going, given message `key`: what a DM wake starts.
fn going_run(company: &Path, key: &str) -> u32 {
    let open = loomfox_core::Company::open(company).unwrap();
    let project = open.projects().into_iter().find(|project| project.id == "booking").unwrap();
    std::fs::create_dir_all(project.sessions_dir()).unwrap();
    let file = project.sessions_dir().join("2026-12-29-000000-s1.jsonl");
    std::fs::write(&file, format!("{{\"ts\":\"{}\",\"event\":\"start\",\"agent\":\"claude\",\"fox\":\"fern\"}}\n", loomfox_core::time::now())).unwrap();
    let new = loomfox_core::dispatch::NewRun {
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
    let run = loomfox_core::dispatch::start(company, new).unwrap();
    loomfox_core::turn::begin(company, &run, None, Some(key.into()));
    run.n
}

fn asks(company: &Path, id: &str) -> Vec<records::Ask> {
    records::read(company, &design::open(company, id).unwrap()).asks
}

fn send(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext, text: &str) {
    shell.update_in(cx, |shell, window, cx| {
        shell.ds_compose(text, window, cx);
        shell.ds_send(window, cx);
    });
    cx.run_until_parked();
}

/// With no designs the page says what to do. New design is prompt-first: the question, the box
/// with the project, versions and bot chips; Return sends, which makes an untitled design, asks
/// Fern in a direct message naming it, and opens it.
#[gpui::test]
fn new_design_asks_first_and_names_later(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    let messages = deliver_as(|_| Sent::Run { run: 99, message: None });
    let (shell, cx) = open(cx, root);
    assert!(shown(cx, "ds-empty"), "the empty library says what to do");
    assert!(!shown(cx, "ds-search"), "nothing to search yet");
    click(cx, "ds-new");
    assert_eq!(page(&shell, cx), Page::NewDesign);
    assert!(shown(cx, "ds-ask-title") && shown(cx, "ds-ask") && shown(cx, "ds-ask-line"));
    assert!(shown(cx, "ds-project") && shown(cx, "ds-count") && shown(cx, "ds-bot") && !shown(cx, "ds-scope"));
    assert!(!company.join("designs").exists(), "nothing is made before it is sent");
    // The box has focus: typing and Return send.
    cx.simulate_input("A pricing page with three plans");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(page(&shell, cx), Page::Design("untitled-design".into()));
    let made = design::open(&company, "untitled-design").unwrap();
    assert_eq!((made.name.as_str(), made.project.as_str()), (design::UNTITLED, "booking"));
    let asked = asks(&company, "untitled-design");
    assert_eq!(asked.len(), 1);
    assert_eq!((asked[0].bot.as_str(), asked[0].count, asked[0].pages[0].page.as_str()), ("fern", 3, "page-1"));
    assert_eq!(asked[0].sent, Some(Sent::Run { run: 99, message: None }));
    let messages = messages.borrow();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].0, "fern");
    assert!(messages[0].1.starts_with("A pricing page with three plans"), "{}", messages[0].1);
    assert!(messages[0].1.contains("design untitled-design, page page-1, 3 new versions") && messages[0].1.contains("loomfox design rename"), "{}", messages[0].1);
    // Your words are the brief, on the page.
    assert!(shown(cx, "ds-asked-0"));
    // Designs › goes back, where the card is.
    click(cx, "ds-back");
    assert_eq!(page(&shell, cx), Page::Designs);
    assert!(shown(cx, "ds-card-0") && !shown(cx, "ds-empty"));
}

/// No bot to ask, or no project: the line says what to do first and sending makes nothing.
#[gpui::test]
fn asking_needs_a_bot_and_a_project(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    let messages = deliver_as(|_| Sent::Run { run: 99, message: None });
    std::fs::remove_dir_all(company.join("foxes")).unwrap();
    let (shell, cx) = open(cx, root);
    click(cx, "ds-new");
    assert!(shown(cx, "ds-ask-line") && !shown(cx, "ds-bot"));
    send(&shell, cx, "A pricing page");
    assert!(shown(cx, "ds-ask-error") && !company.join("designs").exists());

    std::fs::create_dir_all(company.join("foxes/fern/memories")).unwrap();
    std::fs::write(company.join("foxes/fern/fox.toml"), "name = \"Fern\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n").unwrap();
    std::fs::remove_dir_all(company.join("projects")).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    click(cx, "ds-back");
    click(cx, "ds-new");
    assert!(shown(cx, "ds-bot") && !shown(cx, "ds-project"));
    send(&shell, cx, "A pricing page");
    assert!(shown(cx, "ds-ask-error") && !company.join("designs").exists());
    assert!(messages.borrow().is_empty());
}

/// The bot whose role says design draws unless you choose; then the one you asked last.
#[gpui::test]
fn the_design_bot_is_asked_by_default(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    deliver_as(|_| Sent::Run { run: 99, message: None });
    std::fs::create_dir_all(company.join("foxes/mira/memories")).unwrap();
    std::fs::write(company.join("foxes/mira/fox.toml"), "name = \"Mira\"\nrole = \"Product designer\"\nreports_to = \"GOD\"\nmodel = \"\"\n").unwrap();
    booking(&company);
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    send(&shell, cx, "Bigger slots");
    assert_eq!(asks(&company, "booking-form")[0].bot, "mira");
}

/// Asked to draw, the page shows the bot drawing, a column for each version to come, and the
/// versions as the bot saves them (read again as the company is, no restart); once all came it
/// is done.
#[gpui::test]
fn versions_arrive_while_the_bot_draws(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    deliver_as(|company| Sent::Run { run: going_run(company, "k1"), message: Some("k1".into()) });
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    assert!(!shown(cx, "ds-ask"), "no prompt under the canvas: you ask in Comments");
    send(&shell, cx, "Bigger slots");
    assert!(shown(cx, "ds-ask-note") && !shown(cx, "ds-retry"));
    assert!(shown(cx, "ds-canvas"));
    // The canvas sizes itself to its box: it must get the room left, not 0 high.
    let canvas = cx.debug_bounds("ds-canvas").unwrap();
    assert!(canvas.size.height > px(200.0), "the canvas has no room: {canvas:?}");
    assert_eq!(states(&shell, cx), ids(&[("a", FrameState::Ready), ("b", FrameState::Ready), ("waiting-0", FrameState::Waiting), ("waiting-1", FrameState::Waiting), ("waiting-2", FrameState::Waiting)]), "three to come");
    let line = shell.read_with(cx, |shell, _| {
        let company = shell.current_company().unwrap();
        company.designs.iter().find(|view| view.design.id == "booking-form").unwrap().asks[0].1.clone()
    });
    assert_eq!(line, loomfox_core::design::asking::State::Drawing { done: 0, wanted: 3 });

    // Fern starts one and saves it.
    design::start_version(&company, "booking-form", "pick-a-time", None, Author::Bot("fern".into())).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert_eq!(states(&shell, cx), ids(&[("a", FrameState::Ready), ("b", FrameState::Ready), ("c", FrameState::Drawing), ("waiting-0", FrameState::Waiting), ("waiting-1", FrameState::Waiting)]), "C being drawn, two to come");
    let draft = Draft { target: Target::Existing("c".into()), html: "<h1>Slots</h1>", assets: None, title: None, author: Author::Bot("fern".into()) };
    design::save_version(&company, "booking-form", "pick-a-time", draft).unwrap();
    save(&company, "booking-form", "pick-a-time", "<h1>Slots</h1>", "D");
    save(&company, "booking-form", "pick-a-time", "<h1>Slots</h1>", "E");
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert_eq!(states(&shell, cx), ids(&[("a", FrameState::Ready), ("b", FrameState::Ready), ("c", FrameState::Ready), ("d", FrameState::Ready), ("e", FrameState::Ready)]), "all came");
    assert!(!shown(cx, "ds-ask-note"));
}

/// A bot that stopped short says so with Retry, which asks again for what is missing only;
/// All pages asks for each page.
#[gpui::test]
fn a_bot_that_stopped_short_can_be_asked_again(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let messages = deliver_as(|_| Sent::Run { run: 99, message: None });
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    send(&shell, cx, "Bigger slots");
    save(&company, "booking-form", "pick-a-time", "<h1>Slots</h1>", "C");
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert!(shown(cx, "ds-ask-note") && shown(cx, "ds-retry"), "run 99 is gone: stopped with one of three");
    assert!(states(&shell, cx).iter().all(|(_, state)| *state == FrameState::Ready), "nothing more to come");
    // The count is this ask's: A and B were there before it.
    let note = shell.read_with(cx, |shell, _| {
        let company = shell.current_company().unwrap();
        let view = company.designs.iter().find(|view| view.design.id == "booking-form").unwrap();
        let (ask, state) = &view.asks[0];
        super::prompt::ask_note(company, ask, state).unwrap()
    });
    assert_eq!(note, ("Fern stopped with 1 of the 3 new versions saved.".to_string(), true));
    click(cx, "ds-retry");
    let asked = asks(&company, "booking-form");
    assert_eq!(asked.len(), 2);
    assert_eq!((asked[1].count, asked[1].text.as_str()), (2, "Bigger slots"), "the two missing");
    assert_eq!(messages.borrow().len(), 2);
    assert!(messages.borrow()[1].1.contains("2 new versions"));

    shell.update_in(cx, |shell, _, cx| shell.ds_scope(super::prompt::Scope::All, cx));
    send(&shell, cx, "Same header everywhere");
    let asked = asks(&company, "booking-form");
    let pages: Vec<&str> = asked[2].pages.iter().map(|asked| asked.page.as_str()).collect();
    assert_eq!(pages, ["pick-a-time", "your-details", "done"]);
    assert!(messages.borrow()[2].1.contains("pages pick-a-time, your-details, done"));
    shell.update_in(cx, |shell, _, cx| shell.ds_scope(super::prompt::Scope::Chosen(vec!["done".into()]), cx));
    send(&shell, cx, "A bigger tick");
    assert_eq!(asks(&company, "booking-form")[3].pages[0].page, "done");
}

/// One that never got to the bot says why, with Retry.
#[gpui::test]
fn an_ask_that_never_started_says_why(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    deliver_as(|_| Sent::Failed { why: "Fern is paused.".into() });
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    send(&shell, cx, "Bigger slots");
    assert!(shown(cx, "ds-ask-note") && shown(cx, "ds-retry"));
    assert_eq!(asks(&company, "booking-form")[0].sent, Some(Sent::Failed { why: "Fern is paused.".into() }));
}

/// A card opens its design; each page shows its own versions and comments; drawing and failed
/// A version's own colour names reach the canvas, so Properties can show "Green 600".
#[gpui::test]
fn a_version_brings_the_colours_it_names(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    let new = design::NewDesign { name: "Palette".into(), project: "booking".into(), created_from: None, first_page: Some("Home".into()) };
    design::create(&company, new).unwrap();
    save(&company, "palette", "home", "<style>:root{--green-600:#2f7d6d;--fade:#00000080}</style><button>Book</button>", "Green");
    let (shell, cx) = open(cx, root);
    click(cx, "ds-card-0");
    let tokens: Vec<(String, String)> = frames(&shell, cx).into_iter().flat_map(|frame| frame.tokens).map(|token| (token.name, token.hex)).collect();
    assert_eq!(tokens, [("Green 600".to_string(), "#2f7d6d".to_string())], "see-through colours are left out");
}

/// versions say so.
#[gpui::test]
fn a_design_shows_its_pages_versions_and_comments(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open(cx, root);
    assert!(shown(cx, "ds-card-0") && shown(cx, "ds-search") && shown(cx, "ds-status-0"));
    click(cx, "ds-card-0");
    assert_eq!(page(&shell, cx), Page::Design("booking-form".into()));
    assert!(shown(cx, "ds-page-0") && shown(cx, "ds-page-1") && shown(cx, "ds-page-2"));
    assert_eq!(states(&shell, cx), ids(&[("a", FrameState::Ready), ("b", FrameState::Ready)]), "Pick a time's A and B");
    assert!(shown(cx, "ds-no-comments"), "its comments are on another page");

    click(cx, "ds-page-1");
    assert_eq!(states(&shell, cx), ids(&[("a", FrameState::Ready)]), "Your details has A only");
    assert!(shown(cx, "ds-comment-0") && !shown(cx, "ds-no-comments"));

    click(cx, "ds-page-2");
    assert_eq!(states(&shell, cx), ids(&[("a", FrameState::Drawing), ("b", FrameState::Failed)]), "Done: one being drawn, one that failed");
    assert_eq!(frames(&shell, cx)[1].note.as_deref(), Some("This version couldn't be drawn: No brief for this page"));
    assert!(shown(cx, "ds-no-comments"));
}

/// The library's search and filters narrow the cards, and say when none match.
#[gpui::test]
fn search_and_filters_narrow_the_cards(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let new = design::NewDesign { name: "Studio homepage".into(), project: "booking".into(), created_from: None, first_page: None };
    design::create(&company, new).unwrap();
    let (shell, cx) = open(cx, root);
    assert!(shown(cx, "ds-card-0") && shown(cx, "ds-card-1"));
    click(cx, "ds-status-2");
    assert!(shown(cx, "ds-no-match"), "nothing is picked");
    click(cx, "ds-status-1");
    assert!(shown(cx, "ds-card-0") && shown(cx, "ds-card-1"), "both are being explored");
    let search = shell.read_with(cx, |shell, _| shell.ds.search.clone());
    search.update_in(cx, |input, window, cx| input.set_text("homep", window, cx));
    cx.run_until_parked();
    assert!(shown(cx, "ds-card-0") && !shown(cx, "ds-card-1"), "the search narrows them");
    let names = shell.read_with(cx, |shell, cx| {
        let query = shell.ds.search.read(cx).text().to_string();
        let company = shell.current_company().unwrap();
        company.designs.iter().filter(|view| super::matches(company, view, &query)).map(|view| view.design.name.clone()).collect::<Vec<_>>()
    });
    assert_eq!(names, ["Studio homepage"]);
}

/// A pick shows as Picked while its version is as it was picked, and as changed after.
#[gpui::test]
fn a_changed_pick_is_no_longer_picked(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let found = design::open(&company, "booking-form").unwrap();
    records::pick(&company, &found, "pick-a-time", "a", Author::Person(loomfox_core::fox::GOD.into()), None).unwrap();
    let (shell, cx) = open(cx, root);
    let view = |shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext| shell.read_with(cx, |shell, _| shell.current_company().unwrap().designs[0].clone());
    let picked = view(&shell, cx);
    assert_eq!(picked.status, Some(design::Status::Picked));
    assert_eq!(picked.picked.get("pick-a-time").map(String::as_str), Some("a"));

    std::fs::write(found.page("pick-a-time").unwrap().version("a").unwrap().html_path(), "<h1>Changed by hand</h1>").unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    let changed = view(&shell, cx);
    assert_eq!(changed.status, Some(design::Status::Exploring));
    assert!(changed.picked.is_empty());
    assert_eq!(changed.stale.get("pick-a-time").map(String::as_str), Some("a"));
}

/// A design removed while open says it is gone, with the way back.
#[gpui::test]
fn a_removed_design_says_it_is_gone(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open(cx, root);
    click(cx, "ds-card-0");
    std::fs::remove_dir_all(company.join("designs/booking-form")).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert!(shown(cx, "ds-gone") && shown(cx, "ds-back"));
    click(cx, "ds-back");
    assert!(shown(cx, "ds-empty"));
}

/// Designs has its sidebar row and ⌘K entry, and a saved Designs page opens again.
#[gpui::test]
fn designs_are_shown(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open(cx, root.clone());
    assert!(shown(cx, "co-nav-designs"));
    let company_view = shell.read_with(cx, |shell, _| shell.current_company().unwrap().clone());
    assert_eq!(Page::from_key("designs", &company_view), Page::Designs);
    assert_eq!(Page::from_key("design:booking-form", &company_view), Page::Design("booking-form".into()));
    assert_eq!(Page::from_key("design:old", &company_view), Page::Home);
    assert!(crate::shell::organisms::company_find::pages(&[], &[]).iter().any(|hit| hit.page == Page::Designs));
}

/// A version's file names who drew it, so the name is shown plainly with a tooltip and a person
/// is never "You"; the card counts what there is.
#[test]
fn who_drew_a_version_is_never_you() {
    let mut company = CompanyView::default();
    company.profiles.push(crate::data::FoxView { id: "fern".into(), name: "Fern".into(), ..Default::default() });
    let who = |author: Author| drawn_by(&company, &author);
    assert_eq!(who(Author::Bot("fern".into())), Some(("Fern".into(), true)));
    assert_eq!(who(Author::Person(loomfox_core::fox::GOD.into())), Some(("Someone in Terminal".into(), true)));
    assert_eq!(who(Author::Person("someone-else".into())), Some(("Someone in Terminal".into(), true)));
    assert_eq!(who(Author::Bot("ghost".into())), Some(("ghost".into(), true)));
    assert_eq!(who(Author::Imported), Some(("Imported".into(), false)));
    assert_eq!(who(Author::Unknown), None);

    let dir = tempfile::tempdir().unwrap();
    loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("trusted-repos.toml"));
    let company_path = dir.path().join("co");
    std::fs::create_dir_all(company_path.join("projects/booking")).unwrap();
    booking(&company_path);
    let view = crate::data::DesignView::read(&company_path, design::open(&company_path, "booking-form").unwrap());
    assert_eq!(card_facts(&company, &view), "booking · 3 pages · 5 versions · 1 comment");
    let (before, name, after) = card_when(&company, &view);
    assert_eq!((before.as_str(), name), ("Drawn by ", Some(("Fern".into(), true))));
    assert!(after.starts_with(" · "), "{after}");
}

/// A design file that says you drew it shows "Someone in Terminal" on its card and its version,
/// with the tooltip, and nowhere "You".
#[gpui::test]
fn a_file_naming_you_never_shows_you(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    let new = design::NewDesign { name: "Pricing".into(), project: "booking".into(), created_from: None, first_page: Some("Prices".into()) };
    design::create(&company, new).unwrap();
    let you = Author::Person(loomfox_core::fox::GOD.into());
    let draft = Draft { target: Target::Next, html: "<h1>Prices</h1>", assets: None, title: Some("Hand drawn".into()), author: you.clone() };
    design::save_version(&company, "pricing", "prices", draft).unwrap();
    let (shell, cx) = open(cx, root);
    let read = |shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, _| {
            let company = shell.current_company().unwrap();
            let view = &company.designs[0];
            assert_eq!(view.design.pages[0].versions[0].author, you);
            let (before, name, after) = card_when(company, view);
            let version = drawn_by(company, &view.design.pages[0].versions[0].author);
            (format!("{before}{}{after}", name.as_ref().map_or("", |(name, _)| name.as_str())), name, version)
        })
    };
    let (line, name, version) = read(&shell, cx);
    assert!(line.starts_with("Drawn by Someone in Terminal · "), "{line}");
    assert_eq!(name, Some(("Someone in Terminal".into(), true)));
    assert_eq!(version, Some(("Someone in Terminal".into(), true)));
    assert!(!line.contains("You"), "{line}");
    assert!(shown(cx, "ds-card-who-0"), "the card names who drew it");
    click(cx, "ds-card-0");
    let frame = frames(&shell, cx).remove(0);
    assert_eq!(frame.who.as_deref(), Some("Someone in Terminal"), "the version names who drew it");
    assert!(frame.who_tip.is_some(), "with a tooltip saying Loomfox can't confirm it");
    assert!(shown(cx, "ds-no-comments"), "no comment, so nothing on the page may say You");
}

#[cfg(feature = "screenshot")]
fn click_probe(cx: &mut VisualTestContext, name: &str) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let bounds = crate::probe::get(name).unwrap_or_else(|| panic!("{name} is shown"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}

/// The chips' menus work by clicking: one version, Fern, and Choose pages with Done ticked.
/// Menu rows are found by where they were drawn, recorded only with the `screenshot` feature.
#[cfg(feature = "screenshot")]
#[gpui::test]
fn the_chips_choose_count_bot_and_pages(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    deliver_as(|_| Sent::Run { run: 99, message: None });
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    click(cx, "ds-count");
    click_probe(cx, "dropdown-item-0");
    click(cx, "ds-bot");
    click_probe(cx, "dropdown-item-0");
    click(cx, "ds-scope");
    click_probe(cx, "dropdown-item-2");
    // Choose pages… keeps the menu open, now with the pages to tick (This page's ticked).
    click_probe(cx, "dropdown-item-6");
    shell.update_in(cx, |shell, window, cx| shell.ds_compose("A bigger tick", window, cx));
    click(cx, "ds-send");
    let asked = asks(&company, "booking-form");
    assert_eq!(asked.len(), 1, "sent by its button");
    let pages: Vec<&str> = asked[0].pages.iter().map(|asked| asked.page.as_str()).collect();
    assert_eq!((asked[0].count, asked[0].bot.as_str(), pages), (1, "fern", vec!["pick-a-time", "done"]));
}

/// After a stop that left a version drawing, a Retry that brings every version is done: the
/// page row no longer says drawing, and the left version says it stopped.
#[gpui::test]
fn a_retry_that_brings_everything_is_done(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    deliver_as(|_| Sent::Run { run: 99, message: None });
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    shell.update_in(cx, |shell, _, cx| shell.ds_scope(super::prompt::Scope::Chosen(vec!["your-details".into()]), cx));
    send(&shell, cx, "Shorter form");
    design::start_version(&company, "booking-form", "your-details", None, Author::Bot("fern".into())).unwrap();
    shell.update_in(cx, |shell, _, _| shell.ds.page = Some("your-details".into()));
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    click(cx, "ds-retry");
    for title in ["C", "D", "E"] {
        save(&company, "booking-form", "your-details", "<h2>Short</h2>", title);
    }
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    let line = shell.read_with(cx, |shell, _| {
        let company = shell.current_company().unwrap();
        let view = company.designs.iter().find(|view| view.design.id == "booking-form").unwrap();
        super::page_line(company, view, view.design.page("your-details").unwrap())
    });
    assert_eq!(line, "5 versions");
    assert!(!shown(cx, "ds-retry") && !shown(cx, "ds-ask-note"), "done");
}

/// A stop before any new version says so, not "0 of 3" beside the versions already there.
#[gpui::test]
fn a_stop_before_any_new_version_says_so(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    deliver_as(|_| Sent::Run { run: 99, message: None });
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    send(&shell, cx, "Bigger slots");
    let note = shell.read_with(cx, |shell, _| {
        let company = shell.current_company().unwrap();
        let view = company.designs.iter().find(|view| view.design.id == "booking-form").unwrap();
        let (ask, state) = &view.asks[0];
        super::prompt::ask_note(company, ask, state).unwrap()
    });
    assert_eq!(note, ("Fern stopped before drawing the 3 new versions you asked for.".to_string(), true));
}

/// [`open`], in a window tall and wide enough for a page's versions, their buttons and the
/// Comments panel's threads to be in view.
fn open_big(cx: &mut TestAppContext, root: PathBuf) -> (gpui::Entity<Shell>, &mut VisualTestContext) {
    let (shell, cx) = open(cx, root);
    cx.simulate_resize(gpui::size(gpui::px(1800.0), gpui::px(1400.0)));
    cx.run_until_parked();
    (shell, cx)
}

/// Reed and Wren join Fern; Wren is paused.
fn more_bots(company: &Path) {
    for (id, name, extra) in [("reed", "Reed", ""), ("wren", "Wren", "paused_reason = \"budget\"\n")] {
        std::fs::create_dir_all(company.join(format!("foxes/{id}/memories"))).unwrap();
        std::fs::write(company.join(format!("foxes/{id}/fox.toml")), format!("name = \"{name}\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n{extra}")).unwrap();
    }
}

fn view_of(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext, id: &str) -> crate::data::DesignView {
    shell.read_with(cx, |shell, _| shell.current_company().unwrap().designs.iter().find(|view| view.design.id == id).unwrap().clone())
}

/// The canvas's key for `page` of design `id` in the company shown.
fn scene(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext, id: &str, page: &str) -> String {
    shell.read_with(cx, |shell, _| {
        let company = shell.current_company().unwrap();
        let view = company.designs.iter().find(|view| view.design.id == id).unwrap();
        super::on_canvas::scene_key(company, view, view.design.page(page).unwrap())
    })
}

/// A comment naming nobody goes to every hired, unpaused bot, the box saying so; an @-name sends
/// it to that bot alone; a reply goes to the thread's bots. Never "Nobody answers".
#[gpui::test]
fn comments_go_where_a_channel_post_would(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    more_bots(&company);
    let messages = deliver_as(|_| Sent::Run { run: 7, message: None });
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    let (all, named, line, named_line) = shell.read_with(cx, |shell, _| {
        let company = shell.current_company().unwrap();
        let all = super::comments::comment_to(company, "Bigger slots", None);
        let named = super::comments::comment_to(company, "@reed bigger slots", None);
        (all.clone(), named.clone(), super::comments::who_answers(company, &all), super::comments::who_answers(company, &named))
    });
    assert_eq!(all, ["fern", "reed"], "Wren is paused");
    assert_eq!((line.as_str(), named.as_slice(), named_line.as_str()), ("Fern and Reed answer", &["reed".to_string()][..], "Reed answers"));
    assert!(shown(cx, "dsc-who"));

    // Sent: kept with who it went to, one message each, on the version chosen.
    shell.update_in(cx, |shell, window, cx| {
        shell.dsc_target(Some("b"), cx);
        shell.dsc_compose("Slots are hard to tap on a phone", window, cx);
        shell.dsc_send(window, cx);
    });
    cx.run_until_parked();
    let found = design::open(&company, "booking-form").unwrap();
    let kept = records::read(&company, &found);
    let comment = kept.comments.iter().find(|comment| comment.text == "Slots are hard to tap on a phone").unwrap();
    assert_eq!((comment.page.as_str(), comment.version.as_str()), ("pick-a-time", "b"));
    assert_eq!(comment.to.iter().map(|each| (each.bot.as_str(), each.sent.clone())).collect::<Vec<_>>(), [("fern", Some(Sent::Run { run: 7, message: None })), ("reed", Some(Sent::Run { run: 7, message: None }))]);
    let sent: Vec<String> = messages.borrow().iter().map(|(bot, _)| bot.clone()).collect();
    assert_eq!(sent, ["fern", "reed"]);
    assert!(messages.borrow()[0].1.contains(&format!("loomfox design comment reply booking-form {} --text", comment.id)), "{}", messages.borrow()[0].1);

    // A reply with no name goes to the thread's bots.
    let thread = comment.clone();
    let to = shell.read_with(cx, |shell, _| super::comments::comment_to(shell.current_company().unwrap(), "Thanks", Some(&thread)));
    assert_eq!(to, ["fern", "reed"]);
}

/// One bot that can't be reached is said under the comment; the others still get it.
#[gpui::test]
fn a_bot_that_cant_be_reached_doesnt_stop_the_others(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    more_bots(&company);
    let calls = Rc::new(std::cell::Cell::new(0));
    let count = calls.clone();
    deliver_as(move |_| {
        count.set(count.get() + 1);
        if count.get() == 1 { Sent::Failed { why: "Fern's folder is gone".into() } } else { Sent::Held { message: None } }
    });
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    shell.update_in(cx, |shell, window, cx| {
        shell.dsc_compose("Try a darker green", window, cx);
        shell.dsc_send(window, cx);
    });
    cx.run_until_parked();
    let found = design::open(&company, "booking-form").unwrap();
    let comment = records::read(&company, &found).comments.into_iter().find(|comment| comment.text == "Try a darker green").unwrap();
    assert!(matches!(comment.to[0].sent, Some(Sent::Failed { .. })) && comment.to[1].sent == Some(Sent::Held { message: None }));
    assert_eq!(calls.get(), 2);
    assert!(shown(cx, "ds-comment-0"));
}

/// A bot held on its folder says so once on the page, under your newest comment it waits on,
/// not under every one; once you allow it (or a grant covers it) the line goes.
#[gpui::test]
fn waiting_for_your_ok_shows_once_and_goes_when_allowed(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    loomfox_core::git::use_trust_file_on_this_thread(_dir.path().join("trusted-repos.toml"));
    booking(&company);
    more_bots(&company);
    deliver_as(|_| Sent::Held { message: None });
    for bot in ["fern", "reed"] {
        let name = if bot == "fern" { "Fern" } else { "Reed" };
        let ask = loomfox_core::approval::AccessRequest {
            fox: bot.into(),
            agent: "Claude Code".into(),
            target: loomfox_core::workflow_chat::dir(&company, bot).to_string_lossy().into_owned(),
            why: format!("Your message to {name} is waiting"),
            ..Default::default()
        };
        loomfox_core::approval::ask_folder(&company, &loomfox_core::approval::NewAccessRequest { ask, name: name.into(), channel: None }).unwrap();
    }
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    for text in ["First ask", "Second ask", "Third ask"] {
        shell.update_in(cx, |shell, window, cx| {
            shell.dsc_compose(text, window, cx);
            shell.dsc_send(window, cx);
        });
        cx.run_until_parked();
    }
    let lines = |shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, _| {
            let company = shell.current_company().unwrap();
            let view = company.designs.iter().find(|view| view.design.id == "booking-form").unwrap();
            let comments: Vec<&Comment> = view.records.as_ref().unwrap().comments.iter().filter(|comment| comment.page == "pick-a-time").collect();
            let held = super::comments::held_lines(company, &comments);
            comments.iter().flat_map(|comment| super::comments::delivery_lines(company, &comment.id, &comment.to, &held).into_iter().map(|(line, _)| format!("{}: {line}", comment.text))).collect::<Vec<_>>()
        })
    };
    let before = lines(&shell, cx);
    assert_eq!(
        before,
        ["Third ask: Fern is waiting for your OK on its folder. Allow it in Needs you.", "Third ask: Reed is waiting for your OK on its folder. Allow it in Needs you."],
        "once each, under the newest"
    );
    let reed = loomfox_core::workflow_chat::held_by(&company, "reed", &loomfox_core::approval::list(&company)).unwrap().clone();
    loomfox_core::approval::folder_allowed(&company, Some("reed"), &reed.access.unwrap().target).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert_eq!(lines(&shell, cx), ["Third ask: Fern is waiting for your OK on its folder. Allow it in Needs you."], "Reed allowed: its line goes");
    // Fern covered by a grant given since, elsewhere (Settings): its request no longer shows
    // anywhere, nor the line.
    let dm = loomfox_core::workflow_chat::dir(&company, "fern");
    loomfox_core::folder_trust::grant_folder(&company, "fern", &dm, &company.join("claude.json"), false).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert!(lines(&shell, cx).is_empty());
    let waiting = shell.read_with(cx, |shell, _| shell.current_company().unwrap().home.approvals.iter().filter(|item| loomfox_core::approval::is_open_folder_ask(item)).count());
    assert_eq!(waiting, 0, "no Allow left in Needs you");
}

/// A bot's reply (written by the session host) shows in the thread as the bot's once the app
/// reads the design again; Resolve folds the thread to a line with Reopen, and it opens again.
#[gpui::test]
fn replies_show_and_threads_resolve_without_going(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    deliver_as(|_| Sent::Run { run: 7, message: None });
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| {
        shell.open_design("booking-form".into(), cx);
        shell.ds.page = Some("your-details".into());
    });
    cx.run_until_parked();
    assert!(shown(cx, "ds-comment-0") && shown(cx, "ds-reply-0") && !shown(cx, "ds-resolved-0"));
    let found = design::open(&company, "booking-form").unwrap();
    records::reply(&company, &found, "c1", Author::Bot("fern".into()), "Made it 40 px tall", Vec::new()).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    let replies = view_of(&shell, cx, "booking-form").records.unwrap().comments[0].replies.clone();
    assert_eq!((replies[1].author.clone(), replies[1].text.as_str()), (Author::Bot("fern".into()), "Made it 40 px tall"));

    // Your reply, from the thread's box: to the thread's bot.
    click(cx, "ds-reply-0");
    assert!(shown(cx, "ds-reply-box-0") && shown(cx, "ds-reply-who-0"));
    shell.update_in(cx, |shell, window, cx| {
        let input = shell.ds.comment.reply_input().unwrap();
        input.update(cx, |input, cx| input.set_text("Looks right".to_string(), window, cx));
        shell.dsc_reply_send("c1", window, cx);
    });
    cx.run_until_parked();
    let thread = view_of(&shell, cx, "booking-form").records.unwrap().comments[0].clone();
    assert_eq!((thread.replies[2].text.as_str(), thread.replies[2].to[0].bot.as_str()), ("Looks right", "fern"));

    click(cx, "ds-resolve-0");
    assert!(view_of(&shell, cx, "booking-form").records.unwrap().comments[0].resolved);
    assert!(!shown(cx, "ds-comment-0") && shown(cx, "ds-resolved-0") && shown(cx, "ds-reopen-0"));
    click(cx, "ds-resolved-line-0");
    click(cx, "ds-reopen-0");
    assert!(!view_of(&shell, cx, "booking-form").records.unwrap().comments[0].resolved);
    assert!(shown(cx, "ds-comment-0"));
}

/// Use A: one confirm picks the version and makes a task for the bot that drew it, with the
/// design and its comments; the version links to the task, and the design is Built once the
/// task is done.
#[gpui::test]
fn use_a_picks_and_makes_a_task_built_when_done(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| {
        shell.open_design("booking-form".into(), cx);
        shell.ds.page = Some("your-details".into());
    });
    cx.run_until_parked();
    click(cx, "ds-use-0");
    assert!(shown(cx, "ds-use-line") && shown(cx, "ds-use-make"));
    assert!(shown(cx, "ds-use-brief") && shown(cx, "ds-use-bot"));
    let shown_brief = shell.read_with(cx, |shell, _| shell.ds.use_a.clone().unwrap().brief);
    click(cx, "ds-use-make");
    cx.run_until_parked();
    let view = view_of(&shell, cx, "booking-form");
    assert_eq!(view.status, Some(design::Status::Picked));
    let (link, done) = view.tasks.get("your-details").cloned().unwrap();
    assert!(!done && link.project == "booking");
    let project = loomfox_core::Project::open(company.join("projects/booking"));
    let task = loomfox_core::task::get(&project, &[], &link.key).unwrap();
    assert_eq!((task.fox.as_deref(), task.title.as_str()), (Some("fern"), "Build booking-form: page your-details, version A"));
    assert!(task.body.contains("loomfox design layers booking-form --page your-details --version a") && task.body.contains("- You: Make the email field bigger") && task.body.contains("  - Fern (written by a bot): Done in A"), "{}", task.body);
    assert!(!task.body.contains(company.to_str().unwrap()), "no file paths");
    assert_eq!(task.body.trim(), shown_brief.trim(), "the task is the one you were shown");
    assert!(shown(cx, "ds-task-0") && !shown(cx, "ds-use-0") && !shown(cx, "ds-use-line"));
    assert!(shell.read_with(cx, |shell, _| shell.current_company().unwrap().designs.iter().any(|view| view.tasks.contains_key("your-details"))));

    loomfox_core::task::set_status(&project, &task, loomfox_core::task::TaskStatus::Done).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert_eq!(view_of(&shell, cx, "booking-form").status, Some(design::Status::Built));

    // The card links to it too; the links open the task in Companies mode.
    shell.update_in(cx, |shell, _, cx| shell.go(Page::Designs, cx));
    assert!(shown(cx, "ds-card-task-0"));
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    shell.update_in(cx, |shell, _, _| shell.ds.page = Some("your-details".into()));
    click(cx, "ds-task-0");
    assert_eq!(page(&shell, cx), Page::Task);
    assert_eq!(shell.read_with(cx, |shell, _| shell.mode), crate::shell::COMPANIES_MODE);
}

/// A version changed while its confirm was open isn't picked: Use is as you saw it.
#[gpui::test]
fn use_a_refuses_a_version_changed_since_shown(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    assert!(shown(cx, "ds-use-1") && !shown(cx, "ds-use-0"), "Use is for the newest version until one is selected");
    select(&shell, cx, "a", "");
    click(cx, "ds-use-0");
    let found = design::open(&company, "booking-form").unwrap();
    std::fs::write(found.page("pick-a-time").unwrap().version("a").unwrap().html_path(), "<h1>Changed</h1>").unwrap();
    click(cx, "ds-use-make");
    cx.run_until_parked();
    assert!(shown(cx, "ds-use-error"));
    assert!(view_of(&shell, cx, "booking-form").picked.is_empty());
}

/// A page with versions or comments you haven't seen has an orange dot until you open it.
#[gpui::test]
fn pages_with_something_new_have_a_dot_until_opened(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    // Pick a time is open (seen); Your details has A and Fern's reply, new to you.
    assert!(!shown(cx, "ds-page-new-0") && shown(cx, "ds-page-new-1"));
    click(cx, "ds-page-1");
    cx.run_until_parked();
    click(cx, "ds-page-0");
    cx.run_until_parked();
    assert!(!shown(cx, "ds-page-new-1"), "seen once opened");
    // A new reply on it is new again.
    let found = design::open(&company, "booking-form").unwrap();
    records::reply(&company, &found, "c1", Author::Bot("fern".into()), "And B too", Vec::new()).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert!(shown(cx, "ds-page-new-1"));
}

/// Who builds a version comes from what Loomfox asked, or the bot drawing goes to by default,
/// never from the author a version's file names; the confirm's chip changes it.
#[gpui::test]
fn use_a_builder_is_from_loomfox_records_and_yours_to_change(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    more_bots(&company);
    // Reed's name in a version's file proves nothing.
    let draft = Draft { target: Target::Next, html: "<h2>Details</h2>", assets: None, title: Some("Reed's".into()), author: Author::Bot("reed".into()) };
    design::save_version(&company, "booking-form", "your-details", draft).unwrap();
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| {
        shell.open_design("booking-form".into(), cx);
        shell.ds.page = Some("your-details".into());
    });
    cx.run_until_parked();
    let (builder, default) = shell.read_with(cx, |shell, _| {
        let company = shell.current_company().unwrap();
        let view = company.designs.iter().find(|view| view.design.id == "booking-form").unwrap();
        (super::use_a::builder(company, view, "your-details", "b"), super::prompt::default_bot(company, Some("booking")))
    });
    assert_eq!(builder, default);
    assert_ne!(builder.as_deref(), Some("reed"));
    click(cx, "ds-use-1");
    shell.update_in(cx, |shell, _, cx| {
        shell.ds_use_bot("wren", cx);
        assert_ne!(shell.ds.use_a.as_ref().unwrap().bot, "wren", "Wren is paused");
        shell.ds_use_bot("reed", cx);
    });
    click(cx, "ds-use-make");
    cx.run_until_parked();
    let (link, _) = view_of(&shell, cx, "booking-form").tasks.get("your-details").cloned().unwrap();
    let project = loomfox_core::Project::open(company.join("projects/booking"));
    assert_eq!(loomfox_core::task::get(&project, &[], &link.key).unwrap().fox.as_deref(), Some("reed"));
}

/// A version picked before (its task not made yet) that changed since isn't given a task.
#[gpui::test]
fn make_the_task_refuses_a_pick_changed_since(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let found = design::open(&company, "booking-form").unwrap();
    records::pick(&company, &found, "your-details", "a", Author::Person(loomfox_core::fox::GOD.into()), None).unwrap();
    let html = found.page("your-details").unwrap().version("a").unwrap().html_path();
    std::fs::write(&html, "<h2>Changed after the pick</h2>").unwrap();
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| {
        shell.open_design("booking-form".into(), cx);
        shell.ds.page = Some("your-details".into());
    });
    cx.run_until_parked();
    // The confirm opens on the version as it is now; the pick was of what it was.
    shell.update_in(cx, |shell, _, cx| shell.ds_use_open("your-details", "a", cx));
    click(cx, "ds-use-make");
    cx.run_until_parked();
    assert!(shown(cx, "ds-use-error"));
    let project = loomfox_core::Project::open(company.join("projects/booking"));
    assert!(loomfox_core::task::list(&project, &[], &|id| id.to_string()).is_empty(), "no task made");
}

/// Export saves the ticked version as one HTML file, two ticked as a zip, and Save the design
/// file every ready version; Import saves a file as the page's next version, cleaned like a
/// bot's draft and marked imported.
#[gpui::test]
fn export_and_import_from_the_design_page(cx: &mut TestAppContext) {
    let (dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    assert!(shown(cx, "ds-import") && shown(cx, "ds-export"));

    click(cx, "ds-export");
    assert!(shown(cx, "ds-export-version-0") && shown(cx, "ds-export-version-1") && shown(cx, "ds-export-design"));
    click(cx, "ds-export-format-html");
    assert!(!shown(cx, "ds-export-sizes"), "HTML has no size");
    let one = dir.path().join("a.html");
    click(cx, "ds-export-go");
    let target = one.clone();
    cx.simulate_new_path_selection(move |_| Some(target));
    cx.run_until_parked();
    let html = std::fs::read_to_string(&one).unwrap();
    assert!(html.contains("When suits you?") && html.contains("data-lf-id"), "{html}");
    assert!(shown(cx, "ds-transfer-note"));

    click(cx, "ds-export");
    assert!(shown(cx, "ds-export-version-1"));
    click(cx, "ds-export-version-1");
    let both = dir.path().join("two.zip");
    click(cx, "ds-export-go");
    let target = both.clone();
    cx.simulate_new_path_selection(move |_| Some(target));
    cx.run_until_parked();
    let zip = std::fs::read(&both).unwrap();
    assert!(zip.starts_with(b"PK\x03\x04"));
    let names = String::from_utf8_lossy(&zip).to_string();
    assert!(names.contains("booking-form/pick-a-time/a.html") && names.contains("booking-form/pick-a-time/b.html") && !names.contains("your-details"));

    click(cx, "ds-export");
    assert!(shown(cx, "ds-export-design"));
    let all = dir.path().join("all.zip");
    click(cx, "ds-export-design");
    let target = all.clone();
    cx.simulate_new_path_selection(move |_| Some(target));
    cx.run_until_parked();
    assert!(String::from_utf8_lossy(&std::fs::read(&all).unwrap()).contains("booking-form/your-details/a.html"));

    let file = dir.path().join("Mockup.html");
    std::fs::write(&file, "<html><body><script>alert(1)</script><h1 onclick=\"x()\">Brought in</h1><img src=\"https://example.com/x.png\"></body></html>").unwrap();
    click(cx, "ds-import");
    cx.simulate_path_prompt_response(move |_| Some(vec![file]));
    cx.run_until_parked();
    let found = design::open(&company, "booking-form").unwrap();
    let new = found.page("pick-a-time").unwrap().version("c").expect("imported as C");
    assert_eq!((new.author.clone(), new.title.as_deref()), (Author::Imported, Some("Mockup")));
    let saved = design::read_html(new).unwrap();
    assert!(saved.contains("Brought in") && !saved.contains("script") && !saved.contains("onclick") && !saved.contains("example.com"), "{saved}");
    assert!(shown(cx, "ds-transfer-note"));
    assert!(frames(&shell, cx).iter().any(|frame| frame.id == "c"), "C is on the canvas");
}

/// Export draws pictures: PNG at 2x by default, the size row only for PNG and JPG, one
/// version as the file itself and several as a zip of pictures named by id and size. Each is
/// drawn from the version as exported (cleaned again, its files inline), never the canvas.
#[cfg(target_os = "macos")]
#[gpui::test]
fn export_draws_pictures_from_the_design_page(cx: &mut TestAppContext) {
    use loomfox_core::design::render::{Format, Scale};
    use super::transfer::tests_drawn;
    let (dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    tests_drawn::take();

    click(cx, "ds-export");
    for id in ["ds-export-format-png", "ds-export-format-jpg", "ds-export-format-svg", "ds-export-format-pdf", "ds-export-format-html", "ds-export-scale-1", "ds-export-scale-2", "ds-export-scale-3", "ds-export-copy"] {
        assert!(shown(cx, id), "{id} is in the menu");
    }
    let state = shell.read_with(cx, |shell, _| (shell.ds.transfer.format, shell.ds.transfer.scale));
    assert_eq!(state, (Format::Png, Scale::new(2).unwrap()), "PNG at 2x first");
    click(cx, "ds-export-format-pdf");
    assert!(!shown(cx, "ds-export-sizes"), "a PDF has no size");
    click(cx, "ds-export-format-png");
    click(cx, "ds-export-scale-3");
    let one = dir.path().join("a.png");
    click(cx, "ds-export-go");
    let target = one.clone();
    cx.simulate_new_path_selection(move |_| Some(target));
    cx.run_until_parked();
    assert!(std::fs::read(&one).unwrap().starts_with(b"\x89PNG"));
    let drawn = tests_drawn::take();
    assert_eq!(drawn.len(), 1);
    let (html, format, scale) = &drawn[0];
    assert_eq!((*format, scale.get()), (Format::Png, 3));
    assert!(html.contains("When suits you?") && html.contains("data-lf-id"), "drawn from the exported document: {html}");
    assert!(shown(cx, "ds-transfer-note"));
    assert!(!shell.read_with(cx, |shell, _| shell.ds.transfer.busy), "busy ends");

    click(cx, "ds-export");
    click(cx, "ds-export-version-1");
    let both = dir.path().join("two.zip");
    click(cx, "ds-export-go");
    let target = both.clone();
    cx.simulate_new_path_selection(move |_| Some(target));
    cx.run_until_parked();
    let names = String::from_utf8_lossy(&std::fs::read(&both).unwrap()).to_string();
    assert!(names.starts_with("PK\u{3}\u{4}") && names.contains("booking-form/pick-a-time/a@3x.png") && names.contains("booking-form/pick-a-time/b@3x.png"), "{names}");
    assert_eq!(tests_drawn::take().len(), 2);
}

/// Copy as image puts the one ticked version on the clipboard as a PNG; with two ticked it
/// does nothing, as there is no one picture to copy.
#[cfg(target_os = "macos")]
#[gpui::test]
fn copy_as_image_puts_a_png_on_the_clipboard(cx: &mut TestAppContext) {
    use loomfox_core::design::render::Format;
    use super::transfer::tests_drawn;
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    tests_drawn::take();

    click(cx, "ds-export");
    click(cx, "ds-export-version-1");
    click(cx, "ds-export-copy");
    assert!(tests_drawn::take().is_empty(), "two ticked: nothing copied");
    click(cx, "ds-export-version-1");
    click(cx, "ds-export-format-pdf");
    click(cx, "ds-export-copy");
    let drawn = tests_drawn::take();
    assert_eq!(drawn.iter().map(|(_, format, scale)| (*format, scale.get())).collect::<Vec<_>>(), vec![(Format::Png, 2)], "always a PNG, at 2x when the format has no size");
    let item = cx.read_from_clipboard().expect("something was copied");
    let image = item.entries().iter().find_map(|entry| match entry {
        gpui::ClipboardEntry::Image(image) => Some(image.clone()),
        _ => None,
    });
    let image = image.expect("an image");
    assert_eq!(image.format, gpui::ImageFormat::Png);
    assert!(image.bytes.starts_with(b"\x89PNG"));
    let note = shell.read_with(cx, |shell, _| shell.ds.transfer.note.clone());
    assert!(note.as_ref().is_some_and(|(line, failed)| line.contains("Copied A") && !failed), "{note:?}");
}

/// The version selected on the canvas is the one ticked when Export opens, and says so.
#[gpui::test]
fn export_ticks_the_selected_version(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    shell.update_in(cx, |shell, _, _| shell.ds.selection = Some(crate::shell::organisms::design_canvas::Selection { version: "b".into(), layer: "main".into() }));
    click(cx, "ds-export");
    let ticked = shell.read_with(cx, |shell, _| shell.ds.transfer.ticked.clone());
    assert_eq!(ticked, vec![("pick-a-time".to_string(), "b".to_string())]);
}

/// The id of the first layer of `version` on `page` with tag `tag`.
fn layer_of(company: &Path, page: &str, version: &str, tag: &str) -> String {
    let found = design::open(company, "booking-form").unwrap();
    design::layers(found.page(page).unwrap().version(version).unwrap()).into_iter().find(|layer| layer.tag == tag).unwrap().id
}

/// The canvas's scene: each ready version with its document and layers to name, who drew it
/// with their face, the bot its prompt asks, a picked one that can't be changed by hand, and
/// every word the editor shows in the app's language.
#[gpui::test]
fn the_canvas_shows_the_pages_versions(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let found = design::open(&company, "booking-form").unwrap();
    records::pick(&company, &found, "pick-a-time", "b", Author::Person(loomfox_core::fox::GOD.into()), None).unwrap();
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    let list = frames(&shell, cx);
    assert_eq!(list[0].name, "A · Calmer, two columns");
    assert_eq!((list[0].who.as_deref(), list[0].bot.as_deref()), (Some("Fern"), Some("fern")));
    assert!(list[0].src.as_deref().is_some_and(|src| src.starts_with("/doc/pick-a-time/a/index.html?r=")));
    assert_eq!(list[0].refusal, None);
    assert_eq!(list[1].tag.as_ref().map(|tag| (tag.text.as_str(), tag.tone)), Some(("Picked", "blue")));
    assert!(list[1].refusal.as_deref().is_some_and(|why| why.starts_with("B is picked")));
    let scene = shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).scene().clone());
    assert_eq!(scene.key, self::scene(&shell, cx, "booking-form", "pick-a-time"));
    assert!(scene.key.ends_with("/booking-form/pick-a-time") && !scene.key.contains(&*company.to_string_lossy()), "company, design and page, never the folder");
    for (key, text) in &scene.copy {
        assert!(!text.is_empty() && text != &format!("dse.{key}"), "{key} has words");
    }
    assert_eq!(scene.fonts.len(), loomfox_core::design::edit::FONTS.len());
}

/// A hand edit is written to the version at once and keeps who drew it; a picked version
/// refuses it and stays as it was.
#[gpui::test]
fn a_hand_edit_is_saved_to_the_version(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    let button = layer_of(&company, "pick-a-time", "a", "button");
    let change = loomfox_core::design::edit::Change::Style(vec![("background-color".into(), "#2f7d6d".into())]);
    let edit = CanvasEvent::Edit { scene: scene(&shell, cx, "booking-form", "pick-a-time"), version: "a".into(), layer: button.clone(), change: change.clone() };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&edit, cx));
    cx.run_until_parked();
    let found = design::open(&company, "booking-form").unwrap();
    let a = found.page("pick-a-time").unwrap().version("a").unwrap();
    assert!(design::read_html(a).unwrap().contains("background-color: #2f7d6d"));
    assert_eq!(a.author, Author::Bot("fern".into()));
    let who = frames(&shell, cx).into_iter().find(|frame| frame.id == "a").unwrap().who;
    assert_eq!(who.as_deref(), Some("Fern, edited by you"), "who drew it stays, marked edited by you");
    // An edit made on a page no longer shown is dropped.
    let stale = CanvasEvent::Edit { scene: scene(&shell, cx, "booking-form", "your-details"), version: "a".into(), layer: button.clone(), change: change.clone() };
    let before = design::read_html(a).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&stale, cx));
    assert_eq!(design::read_html(a).unwrap(), before);

    records::pick(&company, &found, "pick-a-time", "a", Author::Person(loomfox_core::fox::GOD.into()), None).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    let before = design::read_html(a).unwrap();
    let edit = CanvasEvent::Edit { scene: scene(&shell, cx, "booking-form", "pick-a-time"), version: "a".into(), layer: button, change: loomfox_core::design::edit::Change::Locked(true) };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&edit, cx));
    cx.run_until_parked();
    assert_eq!(design::read_html(a).unwrap(), before, "a picked version stays as it was");
}

/// A layer drawn with each tool (Frame, Text, Draw) is written to the version at once,
/// cleaned, with its id: the version keeps who drew it and is marked edited by you, and the
/// canvas knows the new layer so it can be selected. A stale page or a picked version is left
/// as it is.
#[gpui::test]
fn a_drawn_layer_is_saved_and_marks_the_version(cx: &mut TestAppContext) {
    use loomfox_core::design::add::{NewLayer, Shape};
    use loomfox_core::design::edit::Change;
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    let top = layer_of(&company, "pick-a-time", "a", "h1");
    let shapes = [
        ("n0a0a0a01", Shape::Frame { x: 20.0, y: 140.0, width: 160.0, height: 60.0 }),
        ("n0a0a0a02", Shape::Text { x: 24.0, y: 220.0, text: "<b>Free</b>\n취소 가능".into() }),
        ("n0a0a0a03", Shape::Path { points: vec![(10.0, 10.0), (60.0, 40.0), (120.0, 12.0)] }),
    ];
    for (id, shape) in shapes {
        let change = Change::Add(NewLayer { id: id.into(), shape });
        let edit = CanvasEvent::Edit { scene: self::scene(&shell, cx, "booking-form", "pick-a-time"), version: "a".into(), layer: top.clone(), change };
        shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&edit, cx));
        cx.run_until_parked();
        let found = design::open(&company, "booking-form").unwrap();
        let a = found.page("pick-a-time").unwrap().version("a").unwrap().clone();
        let html = design::read_html(&a).unwrap();
        assert_eq!(design::html::clean(&html).html, html, "saved clean");
        assert!(design::layers(&a).iter().any(|layer| layer.id == id), "{id} in {html}");
        assert!(!html.contains("<b>"), "text stays text: {html}");
        assert_eq!(a.author, Author::Bot("fern".into()));
        let frames = frames(&shell, cx);
        let shown = frames.iter().find(|frame| frame.id == "a").unwrap();
        assert_eq!(shown.who.as_deref(), Some("Fern, edited by you"), "who drew it stays, marked edited by you");
        assert!(shown.src.as_deref().is_some_and(|src| src.contains("/doc/pick-a-time/a/")));
    }

    let frame = || Change::Add(NewLayer { id: "n0a0a0a09".into(), shape: Shape::Frame { x: 0.0, y: 0.0, width: 10.0, height: 10.0 } });
    let a = design::open(&company, "booking-form").unwrap().page("pick-a-time").unwrap().version("a").unwrap().clone();
    let before = design::read_html(&a).unwrap();
    let stale = CanvasEvent::Edit { scene: self::scene(&shell, cx, "booking-form", "your-details"), version: "a".into(), layer: top.clone(), change: frame() };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&stale, cx));
    cx.run_until_parked();
    assert_eq!(design::read_html(&a).unwrap(), before, "a stale page draws nothing");
    let found = design::open(&company, "booking-form").unwrap();
    records::pick(&company, &found, "pick-a-time", "a", Author::Person(loomfox_core::fox::GOD.into()), None).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    let edit = CanvasEvent::Edit { scene: self::scene(&shell, cx, "booking-form", "pick-a-time"), version: "a".into(), layer: top, change: frame() };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&edit, cx));
    cx.run_until_parked();
    assert_eq!(design::read_html(&a).unwrap(), before, "a picked version stays as it was");
}

/// Words about a layer go to the bot chosen on the canvas as one new version drawn from that
/// version, naming the layer; the version stays as it was, and the new one is selected (that
/// layer of it) once it shows. A picked version may be drawn from too.
#[gpui::test]
fn words_about_a_layer_draw_a_new_version(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let messages = deliver_as(|company| Sent::Run { run: going_run(company, "k1"), message: Some("k1".into()) });
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    let button = layer_of(&company, "pick-a-time", "a", "button");
    let before = design::read_html(design::open(&company, "booking-form").unwrap().page("pick-a-time").unwrap().version("a").unwrap()).unwrap();
    let prompt = CanvasEvent::Prompt { scene: scene(&shell, cx, "booking-form", "pick-a-time"), version: "a".into(), layer: button.clone(), text: "Make it bigger".into(), bot: "fern".into() };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&prompt, cx));
    cx.run_until_parked();
    let ask = view_of(&shell, cx, "booking-form").asks[0].0.clone();
    assert_eq!((ask.based_on.as_ref().map(|from| (from.version.as_str(), from.layer.as_str())), ask.count), (Some(("a", button.as_str())), 1));
    let (bot, message) = messages.borrow()[0].clone();
    assert_eq!(bot, "fern");
    assert!(message.starts_with("Make it bigger") && message.contains(&format!("data-lf-id=\"{button}\"")) && message.contains("loomfox design draw"), "{message}");
    assert!(shown(cx, "ds-ask-note"));
    assert_eq!(states(&shell, cx).len(), 3, "one new version is waited for");

    // Fern saves it: A is as it was, and C is selected on its button.
    let html = before.replace("Book 10:30", "Book 10:30, bigger");
    let draft = Draft { target: Target::Next, html: &html, assets: None, title: Some("Bigger".into()), author: Author::Bot("fern".into()) };
    let saved = design::save_version(&company, "booking-form", "pick-a-time", draft).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    let found = design::open(&company, "booking-form").unwrap();
    assert_eq!(design::read_html(found.page("pick-a-time").unwrap().version("a").unwrap()).unwrap(), before);
    let select = shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).scene().select.clone());
    assert_eq!(select, Some(SelectNew { ask: ask.id.clone(), version: saved.version.id.clone(), layer: button.clone() }));

    records::pick(&company, &found, "pick-a-time", "a", Author::Person(loomfox_core::fox::GOD.into()), None).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&prompt, cx));
    cx.run_until_parked();
    let asks = view_of(&shell, cx, "booking-form").asks;
    assert_eq!(asks[1].0.based_on.as_ref().map(|from| from.version.as_str()), Some("a"), "a picked version is drawn from too");
}

/// Who a prompt asks first comes from Loomfox's own records (the bot whose ask brought the
/// version), never from the name in the version's file; the canvas offers only working bots,
/// and a prompt for any other bot is refused.
#[gpui::test]
fn a_prompt_asks_the_bot_whose_ask_brought_the_version(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    more_bots(&company);
    // C says Reed drew it, but no ask of Reed's brought it.
    let draft = Draft { target: Target::Next, html: "<p>Claimed</p>", assets: None, title: None, author: Author::Bot("reed".into()) };
    design::save_version(&company, "booking-form", "pick-a-time", draft).unwrap();
    // D came of an ask to Reed.
    let found = design::open(&company, "booking-form").unwrap();
    records::ask(&company, &found, NewAsk { bot: "reed".into(), text: "Another".into(), pages: vec!["pick-a-time".into()], count: 1, based_on: None }).unwrap();
    let draft = Draft { target: Target::Next, html: "<p>Asked</p>", assets: None, title: None, author: Author::Bot("fern".into()) };
    design::save_version(&company, "booking-form", "pick-a-time", draft).unwrap();
    // Fern was asked last (on another page), so draws unless you choose.
    let found = design::open(&company, "booking-form").unwrap();
    records::ask(&company, &found, NewAsk { bot: "fern".into(), text: "Details".into(), pages: vec!["your-details".into()], count: 1, based_on: None }).unwrap();
    let messages = deliver_as(|_| Sent::Run { run: 1, message: None });
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    let fallback = shell.read_with(cx, |shell, _| super::prompt::default_bot(shell.current_company().unwrap(), Some("booking")));
    let scene = shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).scene().clone());
    let bot_of = |id: &str| scene.frames.iter().find(|frame| frame.id == id).unwrap().bot.clone();
    assert_eq!(bot_of("c"), fallback, "not the name in C's own file");
    assert_ne!(fallback.as_deref(), Some("reed"));
    assert_eq!(bot_of("d").as_deref(), Some("reed"));
    let offered: Vec<_> = scene.bots.iter().map(|bot| bot.id.as_str()).collect();
    assert!(offered.contains(&"fern") && offered.contains(&"reed") && !offered.contains(&"wren"), "{offered:?}");
    // Wren is paused: a prompt naming her isn't sent.
    let heading = layer_of(&company, "pick-a-time", "c", "p");
    let prompt = CanvasEvent::Prompt { scene: self::scene(&shell, cx, "booking-form", "pick-a-time"), version: "c".into(), layer: heading, text: "Shorter".into(), bot: "wren".into() };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&prompt, cx));
    cx.run_until_parked();
    assert_eq!(asks(&company, "booking-form").len(), 2, "only the asks made above");
    assert!(messages.borrow().is_empty());
}

/// A comment on a layer is kept on it and, naming nobody, goes to every bot that can answer.
#[gpui::test]
fn a_comment_on_a_layer_goes_to_every_bot(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    more_bots(&company);
    let messages = deliver_as(|_| Sent::Run { run: 1, message: None });
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    let heading = layer_of(&company, "pick-a-time", "b", "h1");
    let comment = CanvasEvent::Comment { scene: scene(&shell, cx, "booking-form", "pick-a-time"), version: "b".into(), layer: heading.clone(), text: "Shorter heading".into() };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&comment, cx));
    cx.run_until_parked();
    let kept = view_of(&shell, cx, "booking-form").records.unwrap().comments.last().cloned().unwrap();
    assert_eq!((kept.version.as_str(), kept.anchor), ("b", Some(records::Anchor::Layer { layer: heading })));
    let mut to: Vec<&str> = kept.to.iter().map(|delivery| delivery.bot.as_str()).collect();
    to.sort_unstable();
    assert_eq!(to, ["fern", "reed"], "Wren is paused");
    assert_eq!(messages.borrow().len(), 2);
}

/// Properties takes the Comments column's room while it is open; the canvas is only on screen on
/// a design's page with versions, and hides under the Use dialog.
#[gpui::test]
fn the_canvas_makes_room_and_hides_under_dialogs(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open_big(cx, root);
    let wanted = |shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        shell.read_with(cx, |shell, cx| !shell.ds.canvas.read(cx).suppressed())
    };
    assert!(!wanted(&shell, cx), "not on the library");
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    assert!(wanted(&shell, cx) && shown(cx, "ds-no-comments"));
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&CanvasEvent::Properties(true), cx));
    assert!(!shown(cx, "ds-no-comments"), "Properties takes the Comments column's room");
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&CanvasEvent::Properties(false), cx));
    assert!(shown(cx, "ds-no-comments"));
    shell.update_in(cx, |shell, _, cx| shell.ds_use_open("pick-a-time", "a", cx));
    assert!(!wanted(&shell, cx), "under the Use dialog");
    shell.update_in(cx, |shell, _, _| shell.ds.use_a = None);
    assert!(wanted(&shell, cx));
    click(cx, "ds-export");
    assert!(!wanted(&shell, cx), "under the Export menu");
    shell.update_in(cx, |shell, _, _| shell.ds.transfer.open = false);
    assert!(wanted(&shell, cx));
    shell.update_in(cx, |shell, _, cx| shell.go(Page::Designs, cx));
    assert!(!wanted(&shell, cx), "back on the library");
    let _ = company;
}

/// [`root`], with Booking a code project (so Code mode has a row for it) and its design.
fn code_root() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (dir, root, company) = root();
    std::fs::remove_dir_all(company.join("projects/booking")).unwrap();
    let new = loomfox_core::project::NewProject {
        name: "booking".into(),
        kind: loomfox_core::project::ProjectKind::Code,
        source: loomfox_core::project::Source::Init,
        lead: None,
        trust_hooks: false,
    };
    loomfox_core::project::create_project(&company, &new, &mut |_| {}).unwrap();
    booking(&company);
    (dir, root, company)
}

/// Code mode on the Booking project's first row, in a big window.
fn open_code(cx: &mut TestAppContext, root: PathBuf) -> (gpui::Entity<Shell>, &mut VisualTestContext) {
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, window, cx| {
        shell.set_mode(crate::shell::CODE_MODE, window, cx);
        let row = shell.rows().first().expect("the project's row").path.clone();
        shell.select_worktree(Some(row), window, cx);
    });
    cx.run_until_parked();
    (shell, cx)
}

/// The Design tabs open in the selected row, with their titles.
fn design_tabs(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Vec<(String, String)> {
    shell.read_with(cx, |shell, cx| {
        let Some(layout) = shell.layout() else { return Vec::new() };
        layout.order().into_iter().flat_map(|pane| layout.panes[&pane].tabs.iter().filter_map(|tab| tab.design().map(|view| (view.read(cx).design().to_string(), tab.title(cx)))).collect::<Vec<_>>()).collect()
    })
}

/// The "+" menu lists the project's designs under its agents; one opens as a Design tab beside
/// the row's terminals, the same view Companies › Designs shows but with no way back there,
/// and opened again it goes to that tab. Its title follows a rename.
#[gpui::test]
fn a_design_opens_as_a_tab_in_code_mode(cx: &mut TestAppContext) {
    let (_dir, root, company) = code_root();
    let (shell, cx) = open_code(cx, root);
    let items = shell.update_in(cx, |shell, window, cx| {
        shell.open_menu(window, cx);
        shell.menu_items(cx)
    });
    assert!(items.contains(&crate::shell::organisms::menu::Item::Design("booking-form".into())), "listed in the + menu");
    cx.run_until_parked();
    click(cx, "menu-design-booking-form");
    assert_eq!(design_tabs(&shell, cx), [("booking-form".to_string(), "Booking form".to_string())]);
    assert_eq!(shell.read_with(cx, |shell, _| shell.mode), crate::shell::CODE_MODE, "still in Code mode");
    assert_eq!(page(&shell, cx), Page::Designs, "Companies mode's page is left as it was");
    assert!(shown(cx, "ds-name") && shown(cx, "dsc") && shown(cx, "ds-canvas"), "the design's own view");
    assert!(!shown(cx, "ds-back"), "no link back to Companies");

    // Opened again: the same tab, not a second one.
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("booking-form", window, cx));
    cx.run_until_parked();
    assert_eq!(design_tabs(&shell, cx).len(), 1);

    // A bot renames it: the tab follows.
    design::rename(&company, "booking-form", "Booking flow").unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert_eq!(design_tabs(&shell, cx), [("booking-form".to_string(), "Booking flow".to_string())]);

    // Searching the menu finds it too.
    let found = shell.update_in(cx, |shell, window, cx| {
        shell.open_menu(window, cx);
        shell.menu.search.update(cx, |input, cx| input.set_text("flow", window, cx));
        shell.menu_items(cx)
    });
    assert!(found.contains(&crate::shell::organisms::menu::Item::Design("booking-form".into())), "{found:?}");
}

/// Asking, commenting and Use work from the tab on the design it holds; the task it makes is
/// only named there, never a link into Companies mode.
#[gpui::test]
fn a_design_tab_asks_comments_and_uses(cx: &mut TestAppContext) {
    let (_dir, root, company) = code_root();
    let messages = deliver_as(|_| Sent::Run { run: 7, message: None });
    let (shell, cx) = open_code(cx, root);
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("booking-form", window, cx));
    cx.run_until_parked();
    send(&shell, cx, "Bigger slots please");
    let asked = asks(&company, "booking-form");
    assert_eq!(asked.len(), 1, "asked on the tab's design");
    assert_eq!(asked[0].pages[0].page, "pick-a-time");

    shell.update_in(cx, |shell, window, cx| {
        shell.dsc_compose("Slots are hard to tap", window, cx);
        shell.dsc_send(window, cx);
    });
    cx.run_until_parked();
    let found = design::open(&company, "booking-form").unwrap();
    assert!(records::read(&company, &found).comments.iter().any(|comment| comment.text == "Slots are hard to tap" && comment.page == "pick-a-time"));
    assert!(messages.borrow().iter().all(|(bot, _)| bot == "fern"));

    shell.update_in(cx, |shell, _, cx| {
        shell.ds.page = Some("your-details".into());
        cx.notify();
    });
    click(cx, "ds-use-0");
    click(cx, "ds-use-make");
    cx.run_until_parked();
    assert!(view_of(&shell, cx, "booking-form").tasks.contains_key("your-details"));
    click(cx, "ds-task-0");
    assert_eq!(shell.read_with(cx, |shell, _| shell.mode), crate::shell::CODE_MODE, "the task line doesn't leave Code mode");
    assert_ne!(page(&shell, cx), Page::Task);
}

/// A Design tab showing beside the one in front, in another pane of a split, says how to show
/// it; a click on it brings it to the front, canvas and all.
#[gpui::test]
fn a_design_tab_beside_the_front_one_shows_when_clicked(cx: &mut TestAppContext) {
    let (_dir, root, _company) = code_root();
    let (shell, cx) = open_code(cx, root);
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("booking-form", window, cx));
    cx.run_until_parked();
    // A pane beside the design's, in front.
    let left = shell.update_in(cx, |shell, _, cx| {
        let layout = shell.layout_mut().unwrap();
        let design = layout.focused;
        let left = layout.split(design, crate::panes::Axis::Row, false).unwrap();
        cx.notify();
        left
    });
    cx.run_until_parked();
    assert!(shown(cx, "ds-show-tab") && !shown(cx, "ds-canvas"), "not in front: the line, no canvas");
    assert!(shell.read_with(cx, |shell, _| shell.active_tab().and_then(|tab| tab.design()).is_none()));
    click(cx, "ds-show-tab");
    let focused = shell.read_with(cx, |shell, _| shell.layout().unwrap().focused);
    assert_ne!(focused, left, "its pane is focused");
    assert!(shell.read_with(cx, |shell, _| shell.active_tab().and_then(|tab| tab.design()).is_some()), "the Design tab is in front");
    assert!(shown(cx, "ds-canvas") && !shown(cx, "ds-show-tab"));
}

/// The tab keeps the keys: ⌘W closes it with nothing clicked first.
#[gpui::test]
fn a_design_tab_closes_with_the_close_key(cx: &mut TestAppContext) {
    let (_dir, root, _company) = code_root();
    cx.update(crate::shell::bind_keys);
    let (shell, cx) = open_code(cx, root);
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("booking-form", window, cx));
    cx.run_until_parked();
    assert_eq!(design_tabs(&shell, cx).len(), 1);
    cx.simulate_keystrokes("cmd-w");
    cx.run_until_parked();
    assert!(design_tabs(&shell, cx).is_empty(), "closed");
}

/// The boxes and the Use confirm are one design's: going to another design's tab clears what
/// was drafted for the first, so it is never sent there. Two Design tabs side by side: only
/// the one in front has the boxes.
#[gpui::test]
fn drafts_stay_with_their_design(cx: &mut TestAppContext) {
    let (_dir, root, company) = code_root();
    let new = design::NewDesign { name: "Pricing".into(), project: "booking".into(), created_from: None, first_page: None };
    design::create(&company, new).unwrap();
    save(&company, "pricing", "page-1", "<h1>Plans</h1>", "Three plans");
    let messages = deliver_as(|_| Sent::Run { run: 7, message: None });
    let (shell, cx) = open_code(cx, root);
    shell.update_in(cx, |shell, window, cx| {
        shell.open_design_tab("booking-form", window, cx);
        shell.dsc_compose("For the booking form", window, cx);
        shell.ds_compose("Bigger slots", window, cx);
    });
    cx.run_until_parked();
    click(cx, "ds-use-1");
    assert!(shown(cx, "ds-use-line"), "Use is open on the booking form");
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("pricing", window, cx));
    cx.run_until_parked();
    assert!(shown(cx, "ds-name"));
    let (comment, ask, using) = shell.read_with(cx, |shell, cx| {
        (shell.ds.comment.input.text.read(cx).text().to_string(), shell.ds.ask.input.text.read(cx).text().to_string(), shell.ds.use_a.clone())
    });
    assert_eq!((comment.as_str(), ask.as_str(), using), ("", "", None), "nothing carried over");
    assert!(!shown(cx, "ds-use-line"));
    shell.update_in(cx, |shell, window, cx| shell.dsc_send(window, cx));
    cx.run_until_parked();
    assert!(messages.borrow().is_empty(), "nothing was sent to Pricing");

    // Side by side: the booking form's tab to a pane of its own, Pricing's in front.
    shell.update_in(cx, |shell, _, cx| {
        let set = shell.layout_mut().unwrap();
        let (pane, ix) = set.order().into_iter().find_map(|pane| set.panes[&pane].tabs.iter().position(|tab| tab.design().is_some_and(|view| view.read(cx).design() == "booking-form")).map(|ix| (pane, ix))).unwrap();
        assert!(set.move_tab(pane, ix, pane, crate::panes::Edge::Right, None));
        let front = set.order().into_iter().find(|pane| set.panes[pane].active_tab().is_some_and(|tab| tab.design().is_some_and(|view| view.read(cx).design() == "pricing"))).unwrap();
        set.focused = front;
        cx.notify();
    });
    cx.run_until_parked();
    let live = shell.read_with(cx, |shell, _| shell.ds.design.clone());
    assert_eq!(live.map(|(_, id)| id).as_deref(), Some("pricing"));
    assert!(shown(cx, "dsc"), "the one in front takes comments");
    // One canvas, in the tab in front, showing that design; on screen in Code mode.
    let (key, frames, on) = shell.read_with(cx, |shell, cx| {
        let canvas = shell.ds.canvas.read(cx);
        (canvas.scene().key.clone(), canvas.scene().frames.len(), !canvas.suppressed())
    });
    assert_eq!((key, frames), (scene(&shell, cx, "pricing", "page-1"), 1));
    assert!(on, "the front Design tab shows its canvas");
}

/// Design ids repeat across companies: the Designs state is keyed by company and id, so a
/// draft for one company's design is never kept for another company's design of the same id,
/// and a Design tab of another company than the one shown draws and takes nothing.
#[gpui::test]
fn the_same_id_in_another_company_starts_afresh(cx: &mut TestAppContext) {
    let (_dir, root, company) = code_root();
    // A second company with its own booking-form.
    let other = company.with_file_name("other");
    std::fs::create_dir_all(other.join("projects/booking")).unwrap();
    std::fs::write(other.join("company.toml"), "name = \"Other Studio\"\n").unwrap();
    std::fs::write(other.join("projects/booking/project.toml"), "name = \"Booking\"\nkind = \"folder\"\n").unwrap();
    booking(&other);
    let (shell, cx) = open_code(cx, root);
    shell.update_in(cx, |shell, window, cx| {
        shell.open_design_tab("booking-form", window, cx);
        shell.dsc_compose("Only for Kitsune", window, cx);
    });
    cx.run_until_parked();
    let kitsune = shell.read_with(cx, |shell, _| shell.ds.design.clone());
    assert_eq!(kitsune, Some((company.clone(), "booking-form".to_string())));

    // The other company's design of the same id, in Companies mode: nothing carried over.
    shell.update_in(cx, |shell, window, cx| {
        let ix = shell.companies.iter().position(|each| each.path == other).unwrap();
        shell.select_company(ix, window, cx);
        shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
        shell.open_design("booking-form".into(), cx);
    });
    cx.run_until_parked();
    let (key, draft) = shell.read_with(cx, |shell, cx| (shell.ds.design.clone(), shell.ds.comment.input.text.read(cx).text().to_string()));
    assert_eq!(key, Some((other.clone(), "booking-form".to_string())));
    assert_eq!(draft, "", "Kitsune's draft isn't kept for Other Studio's design");

    // Kitsune's tab, met while Other Studio is shown, is no design of Other Studio's.
    let (shown, body) = shell.update_in(cx, |shell, _, cx| {
        let tab = shell.tab_sets.values().flat_map(|set| set.panes.values()).flat_map(|pane| pane.tabs.iter()).find_map(|tab| tab.design().cloned()).unwrap();
        shell.mode = crate::shell::CODE_MODE;
        let theme = crate::tokens::theme::ActiveTheme::theme(&**cx).clone();
        let shown = shell.shown_design_key(cx);
        let tab_company = tab.read(cx).company().to_path_buf();
        let _ = shell.design_tab_body(&tab_company, "booking-form", true, tab.entity_id(), &theme, cx);
        (shown, tab_company)
    });
    assert_eq!(body, company);
    assert_ne!(shown.map(|(path, _)| path), Some(other), "never keyed to the company shown");
}

/// A project with no designs: the + menu says where to make one, with no link.
#[gpui::test]
fn the_menu_says_where_to_make_a_design(cx: &mut TestAppContext) {
    let (_dir, root, company) = code_root();
    std::fs::remove_dir_all(company.join("designs")).unwrap();
    let (shell, cx) = open_code(cx, root);
    let items = shell.update_in(cx, |shell, window, cx| {
        shell.open_menu(window, cx);
        shell.menu_items(cx)
    });
    assert!(items.contains(&crate::shell::organisms::menu::Item::NoDesigns));
    assert!(shown(cx, "menu-no-designs"));
}

/// Export works from a Design tab too, on the tab's design.
#[gpui::test]
fn a_design_tab_exports(cx: &mut TestAppContext) {
    let (_dir, root, _company) = code_root();
    let (shell, cx) = open_code(cx, root);
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("booking-form", window, cx));
    cx.run_until_parked();
    click(cx, "ds-export");
    assert!(shown(cx, "ds-export-go"), "the Export menu opens in the tab");
    let design = shell.read_with(cx, |shell, _| shell.ds.transfer.design.clone());
    assert_eq!(design.as_deref(), Some("booking-form"));
}

/// A Design tab draws pictures and copies them too, from the tab's design.
#[cfg(target_os = "macos")]
#[gpui::test]
fn a_design_tab_exports_pictures(cx: &mut TestAppContext) {
    use loomfox_core::design::render::Format;
    use super::transfer::tests_drawn;
    let (dir, root, _company) = code_root();
    let (shell, cx) = open_code(cx, root);
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("booking-form", window, cx));
    cx.run_until_parked();
    tests_drawn::take();
    click(cx, "ds-export");
    click(cx, "ds-export-format-jpg");
    click(cx, "ds-export-scale-1");
    let out = dir.path().join("tab.jpg");
    click(cx, "ds-export-go");
    let target = out.clone();
    cx.simulate_new_path_selection(move |_| Some(target));
    cx.run_until_parked();
    assert!(std::fs::read(&out).unwrap().starts_with(&[0xFF, 0xD8, 0xFF]));
    assert_eq!(tests_drawn::take().iter().map(|(_, format, scale)| (*format, scale.get())).collect::<Vec<_>>(), vec![(Format::Jpg, 1)]);

    click(cx, "ds-export");
    click(cx, "ds-export-copy");
    assert_eq!(tests_drawn::take().len(), 1);
    assert!(cx.read_from_clipboard().is_some_and(|item| item.entries().iter().any(|entry| matches!(entry, gpui::ClipboardEntry::Image(_)))));
    let _ = shell;
}

/// The canvas's Compare as the page draws it now.
fn compare_of(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Option<crate::shell::organisms::design_canvas::CompareScene> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).scene().compare.clone())
}

fn compare(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext, event: crate::shell::organisms::design_canvas::CompareEvent) {
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&CanvasEvent::Compare(event), cx));
    cx.run_until_parked();
}

/// Compare beside Use shows two ready versions side by side; either side changes, its Use opens
/// the same confirm, and Done ends it. Only a page with two ready versions has it, and
/// anything about another page is dropped.
#[gpui::test]
fn compare_shows_two_versions_and_uses_one(cx: &mut TestAppContext) {
    use crate::shell::organisms::design_canvas::CompareEvent;
    let (_dir, root, company) = root();
    booking(&company);
    save(&company, "booking-form", "pick-a-time", "<h1>Pick a day</h1>", "Calendar");
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    assert!(compare_of(&shell, cx).is_none());
    click(cx, "ds-compare");
    let shown_now = compare_of(&shell, cx).expect("comparing");
    assert_eq!((shown_now.left.as_str(), shown_now.right.as_str()), ("b", "c"), "the newest two");
    assert_eq!(shown_now.choices.iter().map(|choice| choice.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
    assert_eq!(shown_now.choices[0].use_label.as_deref(), Some("Use A"));
    assert!(shown_now.choices[2].name.contains("Calendar"));

    let scene = self::scene(&shell, cx, "booking-form", "pick-a-time");
    compare(&shell, cx, CompareEvent::Set { scene: scene.clone(), left: "a".into(), right: "c".into() });
    let after = compare_of(&shell, cx).unwrap();
    assert_eq!((after.left.as_str(), after.right.as_str()), ("a", "c"));
    let other_page = self::scene(&shell, cx, "booking-form", "your-details");
    compare(&shell, cx, CompareEvent::Set { scene: other_page, left: "b".into(), right: "c".into() });
    assert_eq!(compare_of(&shell, cx).unwrap().left, "a", "another page's is dropped");

    compare(&shell, cx, CompareEvent::Use { scene: scene.clone(), version: "c".into() });
    assert_eq!(shell.read_with(cx, |shell, _| shell.ds.use_a.as_ref().map(|using| (using.page.clone(), using.version.clone()))), Some(("pick-a-time".into(), "c".into())));
    assert!(shown(cx, "ds-use-make"));
    shell.update_in(cx, |shell, _, _| shell.ds.use_a = None);

    compare(&shell, cx, CompareEvent::End { scene: scene.clone() });
    assert!(compare_of(&shell, cx).is_none());

    // Pressed again, it ends; a page change ends it too.
    click(cx, "ds-compare");
    assert!(compare_of(&shell, cx).is_some());
    click(cx, "ds-compare");
    assert!(compare_of(&shell, cx).is_none());
    click(cx, "ds-compare");
    click(cx, "ds-page-1");
    assert!(compare_of(&shell, cx).is_none() && shell.read_with(cx, |shell, _| shell.ds.compare.is_none()));
    assert!(!shown(cx, "ds-compare"), "one ready version: nothing to compare");

    // A version that stops being ready leaves Compare.
    shell.update_in(cx, |shell, _, _| shell.ds.page = Some("pick-a-time".into()));
    click(cx, "ds-compare");
    design::set_state(&company, "booking-form", "pick-a-time", "c", VersionState::Failed, None).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    assert!(compare_of(&shell, cx).is_none());
}

/// A company with a hired, unpaused bot never leaves a version without someone to ask: every
/// version names a bot the canvas lists, also one you drew or imported and one by a paused bot.
#[gpui::test]
fn every_version_has_a_bot_to_ask_while_one_works(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    more_bots(&company);
    let draft = Draft { target: Target::Next, html: "<h1>Mine</h1>", assets: None, title: None, author: Author::Person(loomfox_core::fox::GOD.into()) };
    design::save_version(&company, "booking-form", "pick-a-time", draft).unwrap();
    let draft = Draft { target: Target::Next, html: "<h1>Wren's</h1>", assets: None, title: None, author: Author::Bot("wren".into()) };
    design::save_version(&company, "booking-form", "pick-a-time", draft).unwrap();
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    let check = |shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext, want: &[&str]| {
        let frames = frames(shell, cx);
        let bots: Vec<String> = shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).scene().bots.iter().map(|bot| bot.id.clone()).collect());
        assert_eq!(bots, want, "the bots you may ask");
        assert_eq!(frames.len(), 4, "A, B, yours and Wren's");
        for frame in frames {
            let bot = frame.bot.unwrap_or_else(|| panic!("{} has no bot to ask", frame.id));
            assert!(bots.contains(&bot), "{} asks {bot}, who can't be asked", frame.id);
        }
    };
    check(&shell, cx, &["fern", "reed"]);

    // Fern paused too: Reed is still there to ask.
    std::fs::write(company.join("foxes/fern/fox.toml"), "name = \"Fern\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\npaused_reason = \"budget\"\n").unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    check(&shell, cx, &["reed"]);
}

/// Opening a design goes to its open tab only when that tab is the same company's: a tab
/// holding another company's design of the same id is never reused.
#[gpui::test]
fn reopening_matches_company_and_id(cx: &mut TestAppContext) {
    let (_dir, root, company) = code_root();
    let other = company.with_file_name("other");
    let (shell, cx) = open_code(cx, root);
    // Another company's booking-form, in this row's tabs.
    shell.update_in(cx, |shell, window, cx| {
        let entity = cx.entity();
        let foreign = gpui::AppContext::new(cx, |cx| crate::shell::organisms::design_tab::DesignTab::new(&entity, other.clone(), "booking-form".into(), "Booking form".into(), cx));
        shell.open_view_tab(crate::tabs::Tab::Design(foreign), window, cx);
        shell.open_design_tab("booking-form", window, cx);
    });
    cx.run_until_parked();
    let companies = shell.read_with(cx, |shell, cx| {
        let layout = shell.layout().unwrap();
        layout.order().into_iter().flat_map(|pane| layout.panes[&pane].tabs.iter().filter_map(|tab| tab.design().map(|view| view.read(cx).company().to_path_buf())).collect::<Vec<_>>()).collect::<Vec<_>>()
    });
    assert_eq!(companies, [other, company.clone()], "a tab of its own, not the other company's");
    // Opened again: this company's tab, no third.
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("booking-form", window, cx));
    cx.run_until_parked();
    assert_eq!(design_tabs(&shell, cx).len(), 2);
}

/// A canvas edit made on one company's design never lands on another company's design of the
/// same id and page: each is its own scene.
#[gpui::test]
fn a_canvas_edit_stays_with_its_company(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let other = company.with_file_name("other");
    std::fs::create_dir_all(other.join("projects/booking")).unwrap();
    std::fs::write(other.join("company.toml"), "name = \"Other Studio\"\n").unwrap();
    std::fs::write(other.join("projects/booking/project.toml"), "name = \"Booking\"\nkind = \"folder\"\n").unwrap();
    booking(&other);
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    let first = scene(&shell, cx, "booking-form", "pick-a-time");
    // The same design and page in Other Studio, shown before an edit made on the first arrives.
    shell.update_in(cx, |shell, window, cx| {
        let ix = shell.companies.iter().position(|each| each.path == other).unwrap();
        shell.select_company(ix, window, cx);
        shell.open_design("booking-form".into(), cx);
    });
    cx.run_until_parked();
    let second = scene(&shell, cx, "booking-form", "pick-a-time");
    assert_ne!(first, second);
    let button = layer_of(&other, "pick-a-time", "a", "button");
    let change = loomfox_core::design::edit::Change::Style(vec![("background-color".into(), "#2f7d6d".into())]);
    let found = design::open(&other, "booking-form").unwrap();
    let a = found.page("pick-a-time").unwrap().version("a").unwrap().clone();
    let before = design::read_html(&a).unwrap();
    let late = CanvasEvent::Edit { scene: first, version: "a".into(), layer: button.clone(), change: change.clone() };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&late, cx));
    cx.run_until_parked();
    assert_eq!(design::read_html(&a).unwrap(), before, "the first company's edit is dropped");
    let edit = CanvasEvent::Edit { scene: second, version: "a".into(), layer: button, change };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&edit, cx));
    cx.run_until_parked();
    assert!(design::read_html(&a).unwrap().contains("background-color: #2f7d6d"), "its own edit lands");
}

/// What is selected on the canvas, as the page knows it.
fn selected(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Option<(String, String)> {
    shell.read_with(cx, |shell, _| shell.ds.selection.as_ref().map(|selection| (selection.version.clone(), selection.layer.clone())))
}

/// Layers: a chip shows another version's tree, a row selects its layer on the canvas, a layer
/// selected there is the tree's version, and a row for a page no longer shown does nothing.
#[gpui::test]
fn layers_select_on_the_canvas_and_follow_it(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    click(cx, "ds-tab-layers");
    assert!(shown(cx, "ds-layer-0") && shown(cx, "ds-layer-1"), "B's heading and field");
    assert!(!shown(cx, "ds-no-comments"), "Comments is behind its tab");

    // A's chip: A in view with its top layer selected.
    click(cx, "ds-layers-version-0");
    let heading = layer_of(&company, "pick-a-time", "a", "h1");
    assert_eq!(selected(&shell, cx), Some(("a".into(), heading)));
    click(cx, "ds-layer-1");
    let button = layer_of(&company, "pick-a-time", "a", "button");
    assert_eq!(selected(&shell, cx), Some(("a".into(), button.clone())));

    // Selected on the canvas: the tree is that version's.
    let field = layer_of(&company, "pick-a-time", "b", "input");
    select(&shell, cx, "b", &field);
    let shown_version = shell.read_with(cx, |shell, _| {
        let view = shell.current_company().unwrap().designs.iter().find(|view| view.design.id == "booking-form").unwrap();
        let page = view.design.page("pick-a-time").unwrap();
        super::side::layers_version(view, page, shell.ds.selection.as_ref().map(|selection| selection.version.as_str())).map(|version| version.id.clone())
    });
    assert_eq!(shown_version.as_deref(), Some("b"));

    // A page no longer shown, or a layer it doesn't have: nothing changes.
    let (here, other) = (scene(&shell, cx, "booking-form", "pick-a-time"), scene(&shell, cx, "booking-form", "your-details"));
    shell.update_in(cx, |shell, _, cx| shell.ds_pick_layer(&other, "a", &button, cx));
    shell.update_in(cx, |shell, _, cx| shell.ds_pick_layer(&here, "a", "lf-nothing", cx));
    shell.update_in(cx, |shell, _, cx| shell.ds_show_version(&here, "zz", cx));
    cx.run_until_parked();
    assert_eq!(selected(&shell, cx), Some(("b".into(), field)));
}

/// Versions: each version with who drew it, a hand edit saying "edited by you", and one
/// pressed selected on the canvas.
#[gpui::test]
fn versions_list_who_drew_them_and_show_one_pressed(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    click(cx, "ds-tab-versions");
    assert!(shown(cx, "ds-version-row-0") && shown(cx, "ds-version-row-1") && shown(cx, "ds-versions-note"));
    click(cx, "ds-version-row-1");
    assert_eq!(selected(&shell, cx), Some(("b".into(), layer_of(&company, "pick-a-time", "b", "h1"))));

    let button = layer_of(&company, "pick-a-time", "a", "button");
    let change = loomfox_core::design::edit::Change::Style(vec![("color".into(), "#ffffff".into())]);
    let edit = CanvasEvent::Edit { scene: scene(&shell, cx, "booking-form", "pick-a-time"), version: "a".into(), layer: button, change };
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&edit, cx));
    cx.run_until_parked();
    let view = view_of(&shell, cx, "booking-form");
    let records = view.records.as_ref().unwrap();
    assert!(records.edited_by_you(&view.design, "pick-a-time", "a") && !records.edited_by_you(&view.design, "pick-a-time", "b"));
    let a = view.design.page("pick-a-time").unwrap().version("a").unwrap();
    assert_eq!(a.author, Author::Bot("fern".into()), "an edit keeps who drew it");
    assert_eq!(super::side::byline(Some("Fern".into()), true, String::new()), "Fern, edited by you");

    // Locked on the canvas: the Layers tree reads it locked once saved.
    let heading = layer_of(&company, "pick-a-time", "a", "h1");
    let lock = CanvasEvent::Edit { scene: scene(&shell, cx, "booking-form", "pick-a-time"), version: "a".into(), layer: heading.clone(), change: loomfox_core::design::edit::Change::Locked(true) };
    let before = shell.read_with(cx, |shell, _| super::side::tree(&shell.outline(&view_of_version(shell, "a"))));
    assert!(before.iter().all(|row| !row.locked), "nothing locked yet");
    shell.update_in(cx, |shell, _, cx| shell.ds_canvas_event(&lock, cx));
    cx.run_until_parked();
    let rows = shell.read_with(cx, |shell, _| super::side::tree(&shell.outline(&view_of_version(shell, "a"))));
    assert!(rows.iter().any(|row| row.id == heading && row.locked), "the tree shows the lock: {rows:?}");
}

/// Version `id` of Pick a time, as the page has it now.
fn view_of_version(shell: &Shell, id: &str) -> design::Version {
    let view = shell.current_company().unwrap().designs.iter().find(|view| view.design.id == "booking-form").unwrap();
    view.design.page("pick-a-time").unwrap().version(id).unwrap().clone()
}

/// Versions: Use and Compare under each ready version; Compare only while the page has two
/// ready versions, and neither moves the canvas's selection as a press on the row would.
#[gpui::test]
fn versions_rows_use_and_compare(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    click(cx, "ds-tab-versions");
    assert!(shown(cx, "ds-version-use-0") && shown(cx, "ds-version-compare-0") && shown(cx, "ds-version-compare-1"));

    click(cx, "ds-version-compare-1");
    let comparing = shell.read_with(cx, |shell, _| shell.ds.compare.as_ref().map(|comparing| (comparing.page.clone(), comparing.left.clone(), comparing.right.clone())));
    assert_eq!(comparing, Some(("pick-a-time".into(), "a".into(), "b".into())));
    assert_eq!(selected(&shell, cx), None, "the row's own press didn't run");
    shell.update_in(cx, |shell, _, cx| shell.ds_compare_close(cx));

    click(cx, "ds-version-use-1");
    let using = shell.read_with(cx, |shell, _| shell.ds.use_a.as_ref().map(|using| (using.page.clone(), using.version.clone())));
    assert_eq!(using, Some(("pick-a-time".into(), "b".into())));
    shell.update_in(cx, |shell, _, cx| {
        shell.ds.use_a = None;
        cx.notify();
    });

    // Your details has one ready version: Use, and nothing to compare it with.
    shell.update_in(cx, |shell, _, cx| {
        shell.ds.page = Some("your-details".into());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(shown(cx, "ds-version-use-0") && !shown(cx, "ds-version-compare-0"));
}

/// A new design's page has no versions yet: the canvas still shows, with its grid and one blank
/// frame named after the page, as a new page in Figma does.
#[gpui::test]
fn a_page_with_no_versions_shows_one_blank_frame_on_the_canvas(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    let new = design::NewDesign { name: "Landing".into(), project: "booking".into(), created_from: None, first_page: Some("Home".into()) };
    design::create(&company, new).unwrap();
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("landing".into(), cx));
    cx.run_until_parked();
    assert!(shown(cx, "ds-canvas"), "the canvas shows for an empty page");
    let canvas = cx.debug_bounds("ds-canvas").unwrap();
    assert!(canvas.size.height > px(200.0), "the canvas has no room: {canvas:?}");
    let frames = frames(&shell, cx);
    assert_eq!(frames.iter().map(|frame| (frame.id.as_str(), frame.state, frame.name.as_str())).collect::<Vec<_>>(), [("empty", FrameState::Empty, "Home")]);
    assert!(shell.read_with(cx, |shell, cx| shell.ds_canvas_wanted(cx)), "the canvas is placed, not hidden");
}

/// Typing @ in the comment box shows the bots it may name, with their pictures, above the box;
/// the word narrows them, and ↵ takes the highlighted one into the box instead of sending.
#[gpui::test]
fn an_at_in_the_comment_box_shows_the_bots_to_name(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let messages = deliver_as(|_| Sent::Run { run: 99, message: None });
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    assert!(!shown(cx, "dsc-picker"), "no picker before an @");
    // Typed as you type it (no forced redraw): the page must redraw for the picker itself.
    shell.update_in(cx, |shell, window, cx| {
        let handle = gpui::Focusable::focus_handle(shell.ds.comment.input.text.read(cx), cx);
        window.focus(&handle, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("Looks good @");
    cx.run_until_parked();
    assert!(cx.debug_bounds("dsc-picker").is_some() && cx.debug_bounds("dsc-pick-0").is_some(), "an @ typed shows the bots");
    shell.update_in(cx, |shell, window, cx| shell.dsc_compose("Looks good @zz", window, cx));
    assert!(!shown(cx, "dsc-picker"), "no bot starts with zz");
    shell.update_in(cx, |shell, window, cx| {
        shell.dsc_compose("Looks good @fe", window, cx);
        let handle = gpui::Focusable::focus_handle(shell.ds.comment.input.text.read(cx), cx);
        window.focus(&handle, cx);
    });
    assert!(shown(cx, "dsc-pick-0"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let text = shell.read_with(cx, |shell, cx| shell.ds.comment.input.text.read(cx).text().to_string());
    assert_eq!(text, "Looks good @Fern ", "↵ takes the bot");
    assert!(messages.borrow().is_empty(), "nothing was sent");
    assert!(!shown(cx, "dsc-picker"));
}

/// The reply box under a thread has the same @ picker, above it: typed as you type, ↵ takes the
/// bot into the reply instead of sending it.
#[gpui::test]
fn an_at_in_a_reply_box_shows_the_bots_to_name(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let messages = deliver_as(|_| Sent::Run { run: 7, message: None });
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| {
        shell.open_design("booking-form".into(), cx);
        shell.ds.page = Some("your-details".into());
    });
    cx.run_until_parked();
    click(cx, "ds-reply-0");
    assert!(shown(cx, "ds-reply-box-0") && !shown(cx, "ds-reply-picker"));
    let before = messages.borrow().len();
    // The box has the keys once opened; type into it as a person does.
    cx.simulate_input("thanks @");
    cx.run_until_parked();
    assert!(cx.debug_bounds("ds-reply-picker").is_some() && cx.debug_bounds("ds-reply-pick-0").is_some(), "an @ in the reply box shows the bots");
    assert!(cx.debug_bounds("dsc-picker").is_none(), "only above the box being typed in");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let text = shell.read_with(cx, |shell, cx| shell.ds.comment.reply_input().unwrap().read(cx).text().to_string());
    assert_eq!(text, "thanks @Fern ", "↵ takes the bot");
    assert_eq!(messages.borrow().len(), before, "nothing was sent");
    assert!(cx.debug_bounds("ds-reply-picker").is_none());
}

/// The canvas's web view draws over all of GPUI, so a toast over the canvas would be cut off at
/// its edge: while one is there, the web view keeps out of its way, and takes its room back once
/// it goes.
#[gpui::test]
fn a_toast_over_the_canvas_is_never_under_it(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    let (shell, cx) = open(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    assert!(shown(cx, "ds-canvas"));
    let area = cx.debug_bounds("ds-canvas").unwrap();
    let showing = |shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext| shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).showing());
    assert_eq!(showing(&shell, cx), Some(area), "the whole canvas, with nothing over it");
    shell.update_in(cx, |shell, _, cx| {
        shell.projects.add.toast = Some(crate::shell::organisms::add_project::AddToast {
            seq: 1,
            company: PathBuf::new(),
            id: None,
            title: "Added Booking".into(),
            line: "It is in the sidebar.".into(),
            undo: vec!["booking".into()],
            ok: true,
        });
        cx.notify();
    });
    assert!(shown(cx, "add-toast"));
    let toast = cx.debug_bounds("add-toast").unwrap();
    assert!(toast.intersects(&area), "the toast is over the canvas: {toast:?} {area:?}");
    let now = showing(&shell, cx).expect("most of the canvas still shows");
    assert!(!now.intersects(&toast), "the web view keeps out of the toast: {now:?} {toast:?}");
    assert!(f32::from(now.size.width) * f32::from(now.size.height) > f32::from(area.size.width) * f32::from(area.size.height) / 2.0, "and keeps most of its room: {now:?}");
    shell.update_in(cx, |shell, _, cx| {
        shell.projects.add.toast = None;
        cx.notify();
    });
    assert!(!shown(cx, "add-toast"));
    assert_eq!(showing(&shell, cx), Some(area), "its room back once the toast goes");
}

/// The comment box and a thread's reply box take files as the other composers do: + picks them,
/// ⌘V pastes a picture, a drop adds them, × takes one out. Sent, the bot's message names each
/// file (copied where its agent reads it), and the thread shows them.
#[gpui::test]
fn files_go_with_comments_and_replies(cx: &mut TestAppContext) {
    let (dir, root, company) = root();
    booking(&company);
    let messages = deliver_as(|_| Sent::Run { run: 7, message: None });
    let mine = dir.path().join("mine");
    std::fs::create_dir_all(&mine).unwrap();
    let (notes, sketch, brief) = (mine.join("notes.txt"), mine.join("sketch.png"), mine.join("brief.pdf"));
    std::fs::write(&notes, "bigger slots").unwrap();
    std::fs::write(&sketch, [0x89, b'P', b'N', b'G']).unwrap();
    std::fs::write(&brief, "%PDF").unwrap();
    let png = {
        let mut bytes = Vec::new();
        image::DynamicImage::new_rgb8(2, 2).write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        bytes
    };
    let (shell, cx) = open_big(cx, root);
    shell.update_in(cx, |shell, _, cx| shell.open_design("booking-form".into(), cx));
    cx.run_until_parked();
    let held = |shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext| shell.read_with(cx, |shell, _| shell.ds.comment.input.files.clone());

    // Dropped on the box (first: a drag from the Finder comes with no click before it).
    let at = cx.debug_bounds("dsc").unwrap().center();
    drop_files(cx, at, &[sketch.clone(), brief.clone()]);
    assert_eq!(held(&shell, cx), [sketch.clone(), brief.clone()], "both dropped files are held");
    // + picks files.
    click(cx, "dsc-attach");
    assert!(cx.did_prompt_for_paths(), "+ asks for files");
    let picked = notes.clone();
    cx.simulate_path_prompt_response(move |_| Some(vec![picked]));
    cx.run_until_parked();
    assert_eq!(held(&shell, cx).len(), 3);
    assert!(shown(cx, "dsc-file-2"), "its chip shows");
    // ⌘V with a picture on the clipboard, in the box.
    click(cx, "dsc-text");
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(gpui::ImageFormat::Png, png.clone()))));
    cx.simulate_keystrokes("cmd-v");
    cx.run_until_parked();
    assert_eq!(held(&shell, cx).len(), 4, "the pasted picture is held");
    // Dropped on the box.
    // × takes the brief out again.
    click(cx, "dsc-file-1-x");
    let now = held(&shell, cx);
    assert_eq!((now.len(), now.contains(&brief)), (3, false));

    shell.update_in(cx, |shell, window, cx| {
        shell.dsc_compose("See the sketch", window, cx);
        shell.dsc_send(window, cx);
    });
    cx.run_until_parked();
    assert!(held(&shell, cx).is_empty(), "the box is empty after sending");
    let (bot, message) = messages.borrow().last().cloned().unwrap();
    assert_eq!(bot, "fern");
    let kept = loomfox_core::workflow_chat::files_dir(&company, "fern");
    for name in ["notes.txt", "sketch.png"] {
        assert!(message.contains(&kept.join(name).display().to_string()), "the message names {name}: {message}");
        assert!(kept.join(name).is_file(), "{name} is where Fern's agent reads it");
    }
    assert!(!message.contains("brief.pdf"));
    let found = design::open(&company, "booking-form").unwrap();
    let comment = records::read(&company, &found).comments.into_iter().find(|comment| comment.text == "See the sketch").unwrap();
    assert_eq!(comment.files.len(), 3, "kept with the comment: {:?}", comment.files);
    let shown_files: &'static str = Box::leak(format!("ds-files-{}", comment.id).into_boxed_str());
    assert!(shown(cx, shown_files), "the thread shows them");

    // The reply box: the same.
    let ix = shell.read_with(cx, |shell, _| {
        let company = shell.current_company().unwrap();
        let view = company.designs.iter().find(|view| view.design.id == "booking-form").unwrap();
        view.records.as_ref().unwrap().comments.iter().filter(|each| each.page == comment.page && !each.resolved).position(|each| each.id == comment.id).unwrap()
    });
    let reply: &'static str = Box::leak(format!("ds-reply-{ix}").into_boxed_str());
    click(cx, reply);
    let boxed: &'static str = Box::leak(format!("ds-reply-box-{ix}").into_boxed_str());
    reply_drop(&shell, cx, boxed, &notes);
    click(cx, "ds-reply-attach");
    let picked = brief.clone();
    cx.simulate_path_prompt_response(move |_| Some(vec![picked]));
    cx.run_until_parked();
    click(cx, "ds-reply-text");
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(gpui::ImageFormat::Png, png.clone()))));
    cx.simulate_keystrokes("cmd-v");
    cx.run_until_parked();
    let reply_held = shell.read_with(cx, |shell, _| shell.ds.comment.reply_files.clone());
    assert_eq!(reply_held.len(), 3, "dropped, picked and pasted: {reply_held:?}");
    assert!(shown(cx, "ds-reply-file-0"));
    cx.simulate_input("thanks");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let (_, message) = messages.borrow().last().cloned().unwrap();
    assert!(message.contains(&kept.join("brief.pdf").display().to_string()), "the reply's message names the brief: {message}");
    let thread = records::read(&company, &found).comments.into_iter().find(|each| each.id == comment.id).unwrap();
    let sent = thread.replies.last().unwrap();
    assert_eq!((sent.text.as_str(), sent.files.len()), ("thanks", 3));
    let shown_reply: &'static str = Box::leak(format!("ds-files-{}", sent.id).into_boxed_str());
    assert!(shown(cx, shown_reply));
}

/// Files dragged in from the Finder and let go at `at`, as the window gets them.
fn drop_files(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>, files: &[PathBuf]) {
    cx.simulate_event(gpui::FileDropEvent::Entered { position: at, paths: gpui::ExternalPaths(files.iter().cloned().collect()) });
    cx.run_until_parked();
    cx.simulate_event(gpui::FileDropEvent::Pending { position: at });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.simulate_event(gpui::FileDropEvent::Submit { position: at });
    cx.run_until_parked();
}


/// [`drop_files`] on the open reply box `boxed`, after what the mouse did since (clicks that
/// opened it): the pointer is let go first, as it is before a drag from the Finder.
fn reply_drop(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext, boxed: &'static str, file: &Path) {
    let before = shell.read_with(cx, |shell, _| shell.ds.comment.reply_files.len());
    let at = cx.debug_bounds(boxed).unwrap().center();
    cx.simulate_mouse_move(at, None, Modifiers::default());
    drop_files(cx, at, &[file.to_path_buf()]);
    assert_eq!(shell.read_with(cx, |shell, _| shell.ds.comment.reply_files.len()), before + 1, "dropped on the reply box");
}
