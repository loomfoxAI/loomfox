use std::path::{Path, PathBuf};

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use loomfox_core::design::records::{self, NewComment};
use loomfox_core::design::{self, Author, Draft, Target, VersionState};

use super::{card_facts, card_when, drawn_by};
use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::templates::companies::Page;

/// A company with a project and a bot, its records kept in the scratch folder on this thread.
fn root() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
    loomfox_core::channel::vouch_on_this_thread();
    crate::data::designs_on_this_thread(true);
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
        anchor: records::Anchor::Layer { layer },
        author: Author::Person(loomfox_core::fox::GOD.into()),
        text: "Make the email field bigger".into(),
    };
    let made = records::comment(company, &found, comment).unwrap();
    records::reply(company, &found, &made.id, Author::Bot("fern".into()), "Done in A").unwrap();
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

fn page(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Page {
    shell.read_with(cx, |shell, _| shell.co.page.clone())
}

/// With no designs the page says what to do; New design takes a name, Return makes it, and the
/// new design opens on its first page.
#[gpui::test]
fn new_design_makes_one_and_opens_it(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    let (shell, cx) = open(cx, root);
    assert!(shown(cx, "ds-empty"), "the empty library says what to do");
    assert!(!shown(cx, "ds-search"), "nothing to search yet");
    click(cx, "ds-new");
    assert!(shown(cx, "ds-new-name") && shown(cx, "ds-new-project-0"), "a name and the project");
    // The only project is picked already; the name box has focus, so Return makes it.
    let name = shell.read_with(cx, |shell, _| shell.ds.new.as_ref().map(|new| (new.name.clone(), new.project.clone()))).unwrap();
    assert_eq!(name.1.as_deref(), Some("booking"));
    name.0.update(cx, |input, cx| input.prefill("Checkout", cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(page(&shell, cx), Page::Design("checkout".into()));
    assert!(company.join("designs/checkout/design.toml").is_file());
    assert!(shown(cx, "ds-name") && shown(cx, "ds-page-0") && shown(cx, "ds-page-empty") && shown(cx, "ds-no-comments"));
    // Designs › goes back, where the card is.
    click(cx, "ds-back");
    assert_eq!(page(&shell, cx), Page::Designs);
    assert!(shown(cx, "ds-card-0") && !shown(cx, "ds-empty"));
}

/// Create without a name says so and keeps the dialog; a company with no project is told to
/// add one, with no Create.
#[gpui::test]
fn new_design_needs_a_name_and_a_project(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    let (shell, cx) = open(cx, root);
    click(cx, "ds-new");
    click(cx, "ds-new-create");
    assert!(shown(cx, "ds-new-error"), "a name is asked for");
    assert!(shell.read_with(cx, |shell, _| shell.ds.new.is_some()));
    click(cx, "ds-new-cancel");
    assert!(!shown(cx, "ds-new-name"));

    std::fs::remove_dir_all(company.join("projects")).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    click(cx, "ds-new");
    assert!(shown(cx, "ds-new-no-project") && !shown(cx, "ds-new-create") && !shown(cx, "ds-new-name"));
}

/// A card opens its design; each page shows its own versions and comments; drawing and failed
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
    assert!(shown(cx, "ds-version-0") && shown(cx, "ds-version-1"), "Pick a time's A and B");
    assert!(shown(cx, "ds-no-comments"), "its comments are on another page");

    click(cx, "ds-page-1");
    assert!(shown(cx, "ds-version-0") && !shown(cx, "ds-version-1"), "Your details has A only");
    assert!(shown(cx, "ds-comment-0") && !shown(cx, "ds-no-comments"));

    click(cx, "ds-page-2");
    assert!(shown(cx, "ds-version-0") && shown(cx, "ds-version-1") && shown(cx, "ds-no-comments"));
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
    records::pick(&company, &found, "pick-a-time", "a", Author::Person(loomfox_core::fox::GOD.into())).unwrap();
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

/// While Designs is off there is no sidebar row, no ⌘K entry, nothing read, and a saved
/// Designs page opens Home.
#[gpui::test]
fn designs_stay_hidden_while_off(cx: &mut TestAppContext) {
    let (_dir, root, company) = root();
    booking(&company);
    crate::data::designs_on_this_thread(false);
    let (shell, cx) = open(cx, root.clone());
    assert!(!shown(cx, "co-nav-designs"));
    let company_view = shell.read_with(cx, |shell, _| shell.current_company().unwrap().clone());
    assert!(company_view.designs.is_empty(), "nothing is read");
    assert_eq!(Page::from_key("designs", &company_view), Page::Home);
    assert!(!crate::shell::organisms::company_find::pages(&[], &[]).iter().any(|hit| hit.page == Page::Designs));

    crate::data::designs_on_this_thread(true);
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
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
    assert!(shown(cx, "ds-version-who-0"), "the version names who drew it");
    assert!(shown(cx, "ds-no-comments"), "no comment, so nothing on the page may say You");
}
