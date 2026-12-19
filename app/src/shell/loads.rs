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
