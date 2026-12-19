//! Reading the Loomfox folder again off the UI thread: which read may run now, and which
//! result may be shown.
//!
//! Every read is numbered when it begins. A result is shown only when no newer read has been
//! shown already, so a read that finishes late (it began before a change, or before a globe
//! switch) never puts older companies back. A reload asked for while one is reading is not
//! started beside it: the running one may have read the folder before the change that asked,
//! so one more follows when it lands.
//!
//! Plain state with no clock, so the rules are tested on their own.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use loomfox_core::git::GitStatus;

use crate::data::CompanyView;

/// Hands out read numbers, from any thread: a read takes its number as it begins reading, so
/// a read that began later has a larger one wherever it ran.
#[derive(Clone, Debug, Default)]
pub(crate) struct Numbers(Arc<AtomicU64>);

impl Numbers {
    /// The number of a read beginning now.
    pub fn take(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// The first number a read that begins from now on can have.
    fn upcoming(&self) -> u64 {
        self.0.load(Ordering::SeqCst) + 1
    }
}

/// The companies and their git status as one read found them, numbered.
pub(crate) struct Read {
    pub n: u64,
    pub companies: Vec<CompanyView>,
    pub git: HashMap<PathBuf, GitStatus>,
}

impl Read {
    /// Reads the active globe's companies now, on this thread (a background one, as a rule).
    pub fn now(numbers: &Numbers, root: Option<PathBuf>) -> Self {
        let n = numbers.take();
        let companies = crate::data::load(root);
        let git = crate::data::statuses(&companies);
        Self { n, companies, git }
    }
}

/// The reads of the active globe's companies, in flight and shown.
#[derive(Debug, Default)]
pub(crate) struct Loads {
    numbers: Numbers,
    /// The newest read shown.
    applied: u64,
    /// Reads numbered below this are dropped whatever happens (they read another globe).
    floor: u64,
    /// A reload is reading now.
    in_flight: bool,
    /// A reload was asked for while one was reading: another runs when it lands.
    dirty: bool,
}

impl Loads {
    /// A reload is asked for: true starts one now; false when one is reading already, which
    /// then runs once more when it lands.
    pub fn begin(&mut self) -> bool {
        if self.in_flight {
            self.dirty = true;
            return false;
        }
        self.in_flight = true;
        true
    }

    /// Numbers for reads on other threads.
    pub fn numbers(&self) -> Numbers {
        self.numbers.clone()
    }

    /// From now on, every read begun before is dropped, even if it lands first and nothing
    /// newer has shown (a globe switch: they read the other globe).
    pub fn fence(&mut self) {
        self.floor = self.numbers.take();
    }

    /// Read `n` came back: whether to show it. Older than what is shown, or than a fence: no.
    pub fn land(&mut self, n: u64) -> bool {
        if n < self.floor || n <= self.applied {
            return false;
        }
        self.applied = n;
        true
    }

    /// The reload in flight is over (shown or dropped): whether another must run now, because
    /// one was asked for while it read.
    pub fn finish(&mut self) -> bool {
        self.in_flight = false;
        std::mem::take(&mut self.dirty)
    }

    /// The first number a read that begins from now on can have: what waits for "a read after
    /// this change" waits for this one or a newer.
    pub fn upcoming(&self) -> u64 {
        self.numbers.upcoming()
    }

    /// The newest read shown.
    pub fn applied(&self) -> u64 {
        self.applied
    }

    /// A reload is reading now.
    #[cfg(test)]
    pub fn reading(&self) -> bool {
        self.in_flight
    }
}

#[cfg(test)]
mod tests {
    use super::Loads;

    #[test]
    fn a_read_that_lands_after_a_newer_one_is_dropped() {
        let mut loads = Loads::default();
        let numbers = loads.numbers();
        // A refresh begins reading, then a change is read right away (a newer read).
        let old = numbers.take();
        let new = numbers.take();
        assert!(loads.land(new), "the newer read shows");
        assert!(!loads.land(old), "the older one, landing late, never puts older companies back");
        assert_eq!(loads.applied(), new);
        // In order, each one shows.
        let (a, b) = (numbers.take(), numbers.take());
        assert!(loads.land(a));
        assert!(loads.land(b));
        // The same read twice shows once.
        assert!(!loads.land(b));
    }

    #[test]
    fn reloads_asked_for_while_one_reads_are_coalesced_into_one_more() {
        let mut loads = Loads::default();
        assert!(loads.begin(), "nothing in flight: it starts");
        assert!(loads.reading());
        // Three more changes while it reads: none starts a read beside it.
        assert!(!loads.begin());
        assert!(!loads.begin());
        assert!(!loads.begin());
        let first = loads.numbers().take();
        assert!(loads.land(first));
        // It may have read before those changes: exactly one more runs.
        assert!(loads.finish());
        assert!(loads.begin(), "the one more");
        let second = loads.numbers().take();
        assert!(loads.land(second));
        assert!(!loads.finish(), "nothing was asked for meanwhile");
        assert!(!loads.reading());
    }

    #[test]
    fn a_fence_drops_every_read_begun_before_it() {
        let mut loads = Loads::default();
        // A reload of the old globe is reading when the globe is switched.
        assert!(loads.begin());
        let old = loads.numbers().take();
        loads.fence();
        let switch = loads.numbers().take();
        // The old globe's read lands first: dropped, though nothing newer has shown yet.
        assert!(!loads.land(old));
        assert!(!loads.finish());
        assert!(loads.land(switch));
        // A read begun after the switch shows.
        let after = loads.numbers().take();
        assert!(loads.land(after));
    }

    #[test]
    fn upcoming_names_the_first_read_that_sees_a_change() {
        let mut loads = Loads::default();
        assert!(loads.begin());
        let reading = loads.numbers().take();
        // A change made while a read is under way: that read may not see it.
        let wanted = loads.upcoming();
        assert!(reading < wanted);
        assert!(!loads.begin());
        assert!(loads.land(reading));
        assert!(loads.applied() < wanted, "what waits for the change still waits");
        assert!(loads.finish());
        assert!(loads.begin());
        let next = loads.numbers().take();
        assert!(next >= wanted, "the read after it does");
    }
}

/// The rules on the real Shell: what waits for a read, a globe switch, and reads landing out
/// of order.
#[cfg(test)]
mod shell_tests {
    use std::cell::Cell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use gpui::{TestAppContext, VisualTestContext};

    use super::Read;
    use crate::shell::Shell;

    /// A company `slug` in globe `globe` under `root`.
    fn company(root: &Path, globe: &str, slug: &str, name: &str) -> PathBuf {
        let dir = root.join(format!("globes/{globe}/companies/{slug}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(root.join(format!("globes/{globe}/globe.toml")), format!("name = \"{globe}\"\n")).unwrap();
        std::fs::write(dir.join("company.toml"), format!("name = \"{name}\"\n")).unwrap();
        dir
    }

    /// Two globes, demo (shown first) and other, a company in each.
    fn two_globes() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        company(&root, "demo", "opn", "Opensource");
        company(&root, "other", "shop", "Shop");
        (dir, root)
    }

    fn open<'a>(cx: &'a mut TestAppContext, root: &Path) -> (gpui::Entity<Shell>, &'a mut VisualTestContext) {
        cx.update(crate::tokens::theme::init);
        let root = root.to_path_buf();
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        cx.run_until_parked();
        (shell, cx)
    }

    fn names(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Vec<String> {
        shell.read_with(cx, |shell, _| shell.companies.iter().map(|company| company.name.clone()).collect())
    }

    #[gpui::test]
    fn what_waits_for_a_read_runs_in_its_globe_and_a_switch_drops_it(cx: &mut TestAppContext) {
        let (_dir, root) = two_globes();
        let (shell, cx) = open(cx, &root);
        let account = shell.read_with(cx, |_, _| crate::data::active_account()).unwrap();
        let other = if account == "demo" { "other" } else { "demo" };
        // In its own globe, it runs once the read lands.
        let ran = Rc::new(Cell::new(false));
        let flag = ran.clone();
        shell.update(cx, |shell, cx| shell.reload_then(cx, move |_, _, _| flag.set(true)));
        assert!(!ran.get(), "it waits for the read");
        cx.run_until_parked();
        assert!(ran.get());
        // Queued, then the globe is switched before the read lands: it never runs there.
        let ran = Rc::new(Cell::new(false));
        let flag = ran.clone();
        let switched = shell.update_in(cx, |shell, window, cx| {
            shell.reload_then(cx, move |_, _, _| flag.set(true));
            shell.switch_globe(other, window, cx)
        });
        assert!(switched);
        cx.run_until_parked();
        assert!(!ran.get(), "asked for in the globe left: dropped");
        assert_eq!(crate::data::active_account().as_deref(), Some(other));
    }

    #[gpui::test]
    fn a_switch_shows_at_once_and_the_globe_fills_in_when_read(cx: &mut TestAppContext) {
        let (_dir, root) = two_globes();
        let (shell, cx) = open(cx, &root);
        let account = crate::data::active_account().unwrap();
        let other = if account == "demo" { "other" } else { "demo" };
        let want = if other == "demo" { "Opensource" } else { "Shop" };
        shell.update_in(cx, |shell, window, cx| assert!(shell.switch_globe(other, window, cx)));
        // At once: the other globe's companies are gone and it says it is opening.
        assert!(shell.read_with(cx, |shell, _| shell.globe_loading.is_some()));
        assert!(names(&shell, cx).is_empty());
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _| shell.globe_loading.is_none()));
        assert_eq!(names(&shell, cx), [want]);
    }

    #[gpui::test]
    fn a_globe_made_after_the_list_was_read_can_be_switched_to(cx: &mut TestAppContext) {
        let (_dir, root) = two_globes();
        let (shell, cx) = open(cx, &root);
        // Made on disk after the Shell read its globes (the New globe wizard, the CLI).
        company(&root, "fresh", "lab", "Lab");
        let switched = shell.update_in(cx, |shell, window, cx| shell.switch_globe("fresh", window, cx));
        assert!(switched, "the list is read again for it");
        cx.run_until_parked();
        assert_eq!(crate::data::active_account().as_deref(), Some("fresh"));
        assert_eq!(names(&shell, cx), ["Lab"]);
        // A globe that isn't anywhere: no switch.
        assert!(!shell.update_in(cx, |shell, window, cx| shell.switch_globe("nowhere", window, cx)));
        assert_eq!(crate::data::active_account().as_deref(), Some("fresh"));
    }

    #[gpui::test]
    fn an_older_read_landing_late_never_puts_older_companies_back(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        company(&root, "demo", "opn", "Opensource");
        let (shell, cx) = open(cx, &root);
        let numbers = shell.read_with(cx, |shell, _| shell.loads.numbers());
        // A read begins, then a company is made and read again: the second read is newer.
        let old = Read::now(&numbers, Some(root.clone()));
        company(&root, "demo", "shop", "Shop");
        let new = Read::now(&numbers, Some(root.clone()));
        let shown = shell.update(cx, |shell, cx| (shell.show_read(new, cx), shell.show_read(old, cx)));
        assert_eq!(shown, (true, false), "the older read is dropped");
        let mut now = names(&shell, cx);
        now.sort();
        assert_eq!(now, ["Opensource", "Shop"]);
    }

    #[gpui::test]
    fn reloads_asked_for_together_read_once_more_and_settle(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        company(&root, "demo", "opn", "Opensource");
        let (shell, cx) = open(cx, &root);
        let before = shell.read_with(cx, |shell, _| shell.loads.applied());
        shell.update(cx, |shell, cx| {
            shell.reload(cx);
            // A change while it reads: coalesced, not a second read beside it.
            company(&root, "demo", "shop", "Shop");
            shell.reload(cx);
            shell.reload(cx);
            assert!(shell.loads.reading());
        });
        cx.run_until_parked();
        let (reading, applied) = shell.read_with(cx, |shell, _| (shell.loads.reading(), shell.loads.applied()));
        assert!(!reading);
        assert!(applied >= before + 2, "the first read and exactly the one more after it");
        assert_eq!(names(&shell, cx).len(), 2, "the change made while it read is shown");
    }

    #[gpui::test]
    fn a_new_company_that_isnt_there_starts_no_kickoff(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        company(&root, "demo", "opn", "Opensource");
        let (shell, cx) = open(cx, &root);
        shell.update_in(cx, |shell, window, cx| {
            shell.open_new_company(window, cx);
            let made = loomfox_core::company_new::Made { dir: root.join("globes/demo/companies/gone"), goal: None, ceo: Some("reed".into()) };
            let spec = loomfox_core::company_new::NewCompany { name: "Gone".into(), goal: "Ship it".into(), ..Default::default() };
            shell.new_company_made(made, spec, None, window, cx);
        });
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(shell.kickoff.is_none(), "no plan is drafted for a company that isn't there");
            assert_eq!(shell.current_company().map(|company| company.name.as_str()), Some("Opensource"));
        });
    }
}
