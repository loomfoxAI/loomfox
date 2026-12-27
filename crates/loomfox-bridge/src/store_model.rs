//! A model of Remove all phones and pairing (`store.rs`), checked in full: every order in which
//! two Loomfoxes resetting, a third pairing a phone and (in a folder opened up to others) another
//! user can take their steps, with every step that can fail failing, and every Loomfox stopping
//! anywhere.
//!
//! The bound: two resets, one pairing, one phone paired before and one new one. The steps are
//! those of [`Store::reset`] and [`Store::add`]; change them here when they change there.
//! [`Store::reset_keeping_mark`] takes the same steps but Unmark, so it leaves pairing off.
//! `docs/BRIDGE.md` says in plain words what this checks.
//!
//! Not modelled: power loss, the network and the encryption; a `bridge/` that isn't there yet or
//! isn't yours; damaged files (they read as [`Read::Tampered`]); signing out one phone.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use stateright::{Checker, Model, Property};

use super::*;

/// The phone paired before anything here, and the one the pairing adds: bits of a list.
const OLD: u8 = 1;
const NEW: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key {
    Old,
    New,
}

/// `bridge/`'s permissions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Folder {
    /// Others can open it, so it is refused.
    others: bool,
    /// Others can change what is in it.
    others_write: bool,
    /// You can change what is in it.
    write: bool,
    /// You can reach what is in it.
    enter: bool,
}

const PRIVATE: Folder = Folder { others: false, others_write: false, write: true, enter: true };
/// 0500, 0400, 0755, 0777 and 0555.
const READ_ONLY: Folder = Folder { write: false, ..PRIVATE };
const NO_ENTRY: Folder = Folder { enter: false, ..READ_ONLY };
const OPEN: Folder = Folder { others: true, ..PRIVATE };
const OPEN_TO_CHANGE: Folder = Folder { others_write: true, ..OPEN };
const OPEN_READ_ONLY: Folder = Folder { write: false, ..OPEN };

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Who {
    A,
    B,
    Pairing,
}

/// Where a Loomfox is: the step it takes next, or how it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
enum At {
    // Remove all phones, before the lock.
    TakeBack,
    MarkFirst,
    Lock,
    // Under the lock.
    MarkLocked,
    DeleteKey,
    DeleteList,
    Sweep,
    Decide,
    MakePrivate,
    MarkPrivate,
    /// The lock file is still the one it holds, or it takes the one there now.
    Relock,
    /// The reset generation is counted ([`GENERATION_FILE`]). One that fails still deletes, but
    /// leaves the mark.
    Count,
    DeleteKeyAgain,
    DeleteListAgain,
    SweepAgain,
    Flush,
    Unmark,
    /// The last flush, and the lock is let go.
    Leave,
    // A pairing, under the lock.
    ReadFolder,
    ReadMark,
    ReadKey,
    ReadList,
    // A pairing alone.
    Ready,
    WriteList,
    WriteKey,
    // How it ended.
    Done,
    Error,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Reset {
    at: At,
    /// A step failed, so this reset reports an error.
    failed: bool,
    /// Whether the last try at the mark left one there.
    marked: bool,
    /// The error says phones may still be let in.
    says: bool,
    /// What it is to remove: what was there when it took the lock, or began if it never got it.
    key: Option<Key>,
    list: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Pairing {
    at: At,
    /// The record as read.
    key: Option<Key>,
    list: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct State {
    folder: Folder,
    mark: bool,
    key: Option<Key>,
    list: u8,
    /// Who holds the lock file there now. One that another user deleted is still held by
    /// whoever locked it, but that keeps nobody else out.
    lock: Option<Who>,
    /// The documented gap: this reset made the folder private just after another user had deleted
    /// its mark and put old files back. Until the mark is back or those files are gone.
    gap: Option<Who>,
    a: Reset,
    b: Reset,
    p: Pairing,
}

impl State {
    /// What [`Files::read`] would accept.
    fn trusted(&self) -> bool {
        !self.folder.others && self.folder.enter && !self.mark && self.key.is_some()
    }

    fn reset(&mut self, who: Who) -> &mut Reset {
        if who == Who::A { &mut self.a } else { &mut self.b }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Outcome {
    Works,
    Fails,
    /// Loomfox stops before the step.
    Stops,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Step(Who, At, Outcome),
    /// Another user, in a folder they can change.
    OtherDeletesMark,
    OtherPutsKeyBack,
    OtherPutsListBack,
    OtherDeletesLock,
}

/// A mistake put back into the model, to show that the rules catch it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bug {
    None,
    /// The folder is made private at once, with the old files still in it.
    PrivateFirst,
    /// A mark that couldn't be written is ignored, and the folder made private without one.
    MarkFailureIgnored,
    /// No second mark under the lock, so another reset's end takes this one's away.
    MarkedOnce,
    /// The error never says phones may still be let in.
    Silent,
    /// A new key is written before the list.
    KeyFirst,
    /// A folder you can't write in isn't taken back.
    NotTakenBack,
    /// A reset doesn't look whether the lock file it holds is still there.
    NoRelock,
}

#[derive(Clone)]
struct Pairs {
    folder: Folder,
    pairing: bool,
    second: bool,
    faults: bool,
    other_user: bool,
    bug: Bug,
    reached: Arc<[AtomicU64; 3]>,
}

impl Model for Pairs {
    type State = State;
    type Action = Action;

    fn init_states(&self) -> Vec<State> {
        let reset = Reset { at: At::TakeBack, failed: false, marked: false, says: false, key: None, list: 0 };
        let off = Reset { at: At::Stopped, ..reset };
        vec![State {
            folder: self.folder,
            mark: false,
            key: Some(Key::Old),
            list: OLD,
            lock: None,
            gap: None,
            a: reset,
            b: if self.second { reset } else { off },
            p: Pairing { at: if self.pairing { At::Ready } else { At::Stopped }, key: None, list: 0 },
        }]
    }

    fn actions(&self, s: &State, out: &mut Vec<Action>) {
        for (who, at) in [(Who::A, s.a.at), (Who::B, s.b.at), (Who::Pairing, s.p.at)] {
            if at >= At::Done {
                continue;
            }
            let (works, fails) = self.can(s, who, at);
            if works {
                out.push(Action::Step(who, at, Outcome::Works));
            }
            if fails {
                out.push(Action::Step(who, at, Outcome::Fails));
            }
            if self.faults {
                out.push(Action::Step(who, at, Outcome::Stops));
            }
        }
        if self.other_user && s.folder.others_write {
            if s.mark {
                out.push(Action::OtherDeletesMark);
            }
            if s.key != Some(Key::Old) {
                out.push(Action::OtherPutsKeyBack);
            }
            if s.list & OLD == 0 {
                out.push(Action::OtherPutsListBack);
            }
            if s.lock.is_some() {
                out.push(Action::OtherDeletesLock);
            }
        }
    }

    fn next_state(&self, s: &State, action: Action) -> Option<State> {
        let mut s = *s;
        match action {
            Action::OtherDeletesMark => s.mark = false,
            Action::OtherPutsKeyBack => s.key = Some(Key::Old),
            Action::OtherPutsListBack => s.list = OLD,
            Action::OtherDeletesLock => s.lock = None,
            Action::Step(who, at, outcome) => {
                self.reached[outcome as usize].fetch_or(1 << at as u8, Ordering::Relaxed);
                if outcome == Outcome::Stops {
                    if s.lock == Some(who) {
                        s.lock = None;
                    }
                    match who {
                        Who::Pairing => s.p = Pairing { at: At::Stopped, key: None, list: 0 },
                        _ => *s.reset(who) = Reset { at: At::Stopped, failed: false, marked: false, says: false, key: None, list: 0 },
                    }
                } else if who == Who::Pairing {
                    pair(&mut s, at, outcome == Outcome::Works, self.bug);
                } else {
                    self.remove_all(&mut s, who, at, outcome == Outcome::Works);
                }
            },
        }
        // A pairing that read the old files in the gap writes them back: over once it is done.
        let read = s.p.key == Some(Key::Old) || s.p.list & OLD != 0;
        if s.mark || (s.key != Some(Key::Old) && s.list & OLD == 0 && !read) {
            s.gap = None;
        }
        Some(s)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![Property::always("A", |m, s| m.rule_a(s)), Property::always("B", |_, s| rule_b(s)), Property::always("C", |_, s| rule_c(s)), Property::always("D", |_, s| rule_d(s))]
    }
}

/// B: when Remove all phones reports an error, either no phone it was to remove is let in, or the
/// error says so. It only gets to say so when its mark couldn't be written either: that both the
/// mark and the deletes (or the lock) fail is the one documented way pairing stays on.
fn rule_b(s: &State) -> bool {
    [(Who::A, s.a), (Who::B, s.b)].iter().all(|(who, r)| {
        let let_in = s.trusted() && s.list & r.list != 0;
        r.at != At::Error || !let_in || (r.says && !r.marked) || others_gap(s, *who)
    })
}

/// C: when it reports success, no phone it was to remove is let in, and the old key is gone.
fn rule_c(s: &State) -> bool {
    [(Who::A, s.a), (Who::B, s.b)].iter().all(|(who, r)| {
        let left = s.trusted() && (s.list & r.list != 0 || s.key == r.key);
        r.at != At::Done || !left || others_gap(s, *who)
    })
}

/// D: a new key is never saved beside an old list.
fn rule_d(s: &State) -> bool {
    s.key != Some(Key::New) || s.list & OLD == 0
}

/// Documented limit: a later reset, not `who`'s own, is in [`State::gap`].
fn others_gap(s: &State, who: Who) -> bool {
    s.gap.is_some_and(|gap| gap != who)
}

impl Pairs {
    /// A: the old files of a folder that was opened up to others are never trusted again, but for
    /// the documented [`State::gap`].
    fn rule_a(&self, s: &State) -> bool {
        let old = s.key == Some(Key::Old) || s.list & OLD != 0;
        !self.folder.others || !s.trusted() || !old || s.gap.is_some()
    }

    /// Whether the step can work, and whether it can fail.
    fn can(&self, s: &State, who: Who, at: At) -> (bool, bool) {
        let writable = s.folder.write && s.folder.enter;
        // Something that must change in the folder: it fails when the folder forbids it, and may
        // fail anyway (a full disk, a read-only one).
        let change = |needed: bool| if !needed { (true, false) } else { (writable, !writable || self.faults) };
        match at {
            At::MarkFirst | At::MarkLocked | At::MarkPrivate => {
                if s.folder.enter { change(!s.mark) } else { (false, true) }
            },
            At::DeleteKey | At::DeleteKeyAgain => if s.folder.enter { change(s.key.is_some()) } else { (false, true) },
            At::DeleteList | At::DeleteListAgain => if s.folder.enter { change(s.list != 0) } else { (false, true) },
            At::Unmark => if s.folder.enter { change(s.mark) } else { (false, true) },
            At::WriteList => change(true),
            At::WriteKey => change(s.key != s.p.key),
            // Waits while another holds it, and gives up after a while. One that can't be opened
            // fails at once.
            At::Lock => (s.folder.enter && s.lock.is_none(), !s.folder.enter || s.lock.is_some_and(|holder| holder != who) || self.faults),
            At::Relock => (s.lock.is_none_or(|holder| holder == who), s.lock != Some(who) && (s.lock.is_some() || self.faults)),
            At::TakeBack => (true, self.faults && !s.folder.others),
            At::Sweep | At::SweepAgain | At::MakePrivate | At::Count | At::Flush | At::Leave => (true, self.faults),
            At::Decide | At::ReadFolder | At::ReadMark | At::ReadKey | At::ReadList | At::Ready => (true, false),
            At::Done | At::Error | At::Stopped => (false, false),
        }
    }

    fn remove_all(&self, s: &mut State, who: Who, at: At, works: bool) {
        let (mut folder, mut mark, mut key, mut list, mut lock) = (s.folder, s.mark, s.key, s.list, s.lock);
        let mut gap = s.gap;
        let r = s.reset(who);
        r.failed |= !works && !matches!(at, At::TakeBack | At::MarkFirst | At::MarkLocked | At::MarkPrivate);
        r.at = match at {
            At::TakeBack => {
                // A list without its key pairs nobody: that pairing hasn't finished.
                (r.key, r.list) = (key, if key.is_some() { list } else { 0 });
                if works && (!folder.others || self.bug == Bug::PrivateFirst) && self.bug != Bug::NotTakenBack {
                    folder = PRIVATE;
                }
                At::MarkFirst
            },
            At::MarkFirst | At::MarkLocked | At::MarkPrivate => {
                mark |= works;
                r.marked = works;
                match at {
                    At::MarkFirst => At::Lock,
                    At::MarkLocked => At::DeleteKey,
                    _ if self.bug == Bug::NoRelock => At::DeleteKeyAgain,
                    _ => At::Relock,
                }
            },
            At::Lock => {
                if works {
                    (r.key, r.list) = (key, list);
                    lock = Some(who);
                    if self.bug == Bug::MarkedOnce { At::DeleteKey } else { At::MarkLocked }
                } else {
                    r.says = !r.marked && self.bug != Bug::Silent;
                    At::Error
                }
            },
            At::Relock if works => {
                lock = Some(who);
                At::Count
            },
            At::Count => At::DeleteKeyAgain,
            At::DeleteKey | At::DeleteKeyAgain => {
                if works {
                    key = None;
                }
                if at == At::DeleteKey { At::DeleteList } else { At::DeleteListAgain }
            },
            At::DeleteList | At::DeleteListAgain => {
                if works {
                    list = 0;
                }
                if at == At::DeleteList { At::Sweep } else { At::SweepAgain }
            },
            At::Sweep if r.failed => At::Leave,
            At::Sweep => At::Decide,
            At::Decide if !r.marked && folder.others && self.bug != Bug::MarkFailureIgnored => At::Leave,
            At::Decide => At::MakePrivate,
            At::MakePrivate if works => {
                if folder.others_write && r.marked && !mark {
                    gap = Some(who);
                }
                folder = PRIVATE;
                At::MarkPrivate
            },
            At::SweepAgain if !r.failed => At::Flush,
            At::MakePrivate | At::Relock | At::SweepAgain => At::Leave,
            At::Flush => At::Unmark,
            At::Unmark => {
                mark &= !works;
                At::Leave
            },
            At::Leave => {
                if lock == Some(who) {
                    lock = None;
                }
                r.says = r.failed && !r.marked && self.bug != Bug::Silent;
                if r.failed { At::Error } else { At::Done }
            },
            At::ReadFolder | At::ReadMark | At::ReadKey | At::ReadList
            | At::Ready | At::WriteList | At::WriteKey | At::Done | At::Error | At::Stopped => unreachable!("{at:?}"),
        };
        (s.folder, s.mark, s.key, s.list, s.lock, s.gap) = (folder, mark, key, list, lock, gap);
    }
}

/// [`Store::add`]: refused (it ends as [`At::Stopped`]) or it pairs [`NEW`].
fn pair(s: &mut State, at: At, works: bool, bug: Bug) {
    let next = match at {
        At::Ready => if s.folder.others { At::Stopped } else { At::Lock },
        At::Lock if works => {
            s.lock = Some(Who::Pairing);
            At::ReadFolder
        },
        At::ReadFolder => if s.folder.others { At::Stopped } else { At::ReadMark },
        At::ReadMark => if s.mark || !s.folder.enter { At::Stopped } else { At::ReadKey },
        At::ReadKey => match s.key {
            Some(key) => {
                s.p.key = Some(key);
                At::ReadList
            },
            // None yet: a new key, and no phones.
            None => {
                s.p.key = Some(Key::New);
                if bug == Bug::KeyFirst {
                    // Written with the list still to come.
                    s.key = s.p.key;
                }
                At::WriteList
            },
        },
        At::ReadList => {
            s.p.list = s.list;
            At::WriteList
        },
        At::WriteList if works => {
            s.list = s.p.list | NEW;
            At::WriteKey
        },
        At::WriteKey if works => {
            s.key = s.p.key;
            At::Stopped
        },
        _ => At::Stopped,
    };
    s.p.at = next;
    if next == At::Stopped {
        s.p = Pairing { at: next, key: None, list: 0 };
        if s.lock == Some(Who::Pairing) {
            s.lock = None;
        }
    }
}

/// The whole model of the current code, from `folder`: two resets, a pairing and every failure.
fn pairs(folder: Folder) -> Pairs {
    Pairs { folder, pairing: true, second: true, faults: true, other_user: folder.others_write, bug: Bug::None, reached: Default::default() }
}

/// The rules that break, each with the way there, once every state was visited.
fn broken(model: Pairs) -> (usize, Vec<(&'static str, Vec<Action>)>) {
    let checker = model.checker().spawn_bfs().join();
    assert!(checker.is_done(), "the search has no limit, so it ends by visiting everything");
    let mut broken: Vec<_> = checker.discoveries().into_iter().map(|(rule, path)| (rule, path.into_actions())).collect();
    broken.sort_by_key(|(rule, _)| *rule);
    (checker.unique_state_count(), broken)
}

const FOLDERS: [Folder; 6] = [PRIVATE, READ_ONLY, NO_ENTRY, OPEN, OPEN_READ_ONLY, OPEN_TO_CHANGE];
const STEPS: std::ops::Range<u8> = At::TakeBack as u8..At::Done as u8;
/// The steps that can't fail: they only look.
const LOOKS: [At; 6] = [At::Decide, At::ReadFolder, At::ReadMark, At::ReadKey, At::ReadList, At::Ready];

/// `reached` holds every step working, every step that can fail failing, and a stop before each.
fn assert_reached(reached: &[AtomicU64; 3]) {
    let all: u64 = STEPS.map(|at| 1 << at).sum();
    let looks: u64 = LOOKS.iter().map(|at| 1 << *at as u8).sum();
    for (outcome, want) in [(Outcome::Works, all), (Outcome::Fails, all & !looks), (Outcome::Stops, all)] {
        let got = reached[outcome as usize].load(Ordering::Relaxed);
        assert_eq!(got, want, "{outcome:?}: the steps reached (bits, in the order of `At`): {got:b}, wanted {want:b}");
    }
}

/// A line in the log of a passing run too, which hides what tests print.
fn report(line: &str) {
    let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("pairing model: {line}\n").as_bytes());
}

#[test]
fn the_rules_hold_in_every_order_and_with_every_failure() {
    let reached: Arc<[AtomicU64; 3]> = Default::default();
    let start = std::time::Instant::now();
    let mut states = 0;
    for folder in FOLDERS {
        let (count, broken) = broken(Pairs { reached: reached.clone(), ..pairs(folder) });
        assert!(broken.is_empty(), "{folder:?}: {broken:#?}");
        states += count;
    }
    assert_reached(&reached);
    report(&format!("{states} states visited in {:?}", start.elapsed()));
    assert!(states > 200_000, "only {states} states: something is never explored");
}

#[test]
fn with_no_failure_a_reset_works_but_where_you_cant_write_in_an_opened_up_folder() {
    let ends = |model: Pairs| {
        let (mut ends, mut left) = (Vec::new(), model.init_states());
        while let Some(state) = left.pop() {
            let next = model.next_states(&state);
            if next.is_empty() {
                ends.push(state.a.at);
            }
            left.extend(next);
        }
        ends
    };
    for folder in FOLDERS {
        let alone = Pairs { pairing: false, second: false, faults: false, other_user: false, ..pairs(folder) };
        assert_eq!(ends(alone), [if folder == OPEN_READ_ONLY { At::Error } else { At::Done }], "{folder:?}");
    }
    let bug = Pairs { pairing: false, second: false, faults: false, bug: Bug::NotTakenBack, ..pairs(READ_ONLY) };
    assert_eq!(ends(bug), [At::Error], "the model tells when it isn't taken back");
}

/// Each mistake breaks the rule it should: the rules aren't true of just anything.
#[test]
fn the_rules_catch_the_mistakes_made_before() {
    for (bug, folder, rule) in [
        (Bug::PrivateFirst, OPEN, "A"),
        (Bug::MarkFailureIgnored, OPEN_TO_CHANGE, "A"),
        (Bug::MarkedOnce, PRIVATE, "B"),
        (Bug::Silent, PRIVATE, "B"),
        (Bug::KeyFirst, PRIVATE, "D"),
        (Bug::NoRelock, OPEN_TO_CHANGE, "C"),
    ] {
        let (_, broken) = broken(Pairs { bug, ..pairs(folder) });
        let rules: Vec<_> = broken.iter().map(|(rule, _)| *rule).collect();
        println!("{bug:?}: {rules:?}");
        assert!(rules.contains(&rule), "{bug:?}: {rules:?}");
    }
}

/// What a real change is told to do at its next step.
enum Go {
    On,
    Fail,
    Stop,
}

enum Event {
    At(Step),
    Ended(Result<(), String>),
}

/// The driver's end of a real change on its own thread, and the change's.
struct Actor {
    events: std::sync::mpsc::Receiver<Event>,
    go: std::sync::mpsc::Sender<Go>,
}
struct Link {
    events: std::sync::mpsc::Sender<Event>,
    go: std::sync::mpsc::Receiver<Go>,
}

thread_local! {
    static LINK: RefCell<Option<Link>> = const { RefCell::new(None) };
}

struct Stopped;

/// `store.rs` calls this before each step: under [`replay`] it waits there to be told what to do.
pub(super) fn step(step: Step) -> Result<(), String> {
    let go = LINK.with_borrow(|link| {
        let link = link.as_ref()?;
        link.events.send(Event::At(step)).ok()?;
        link.go.recv().ok()
    });
    match go {
        None | Some(Go::On) => Ok(()),
        Some(Go::Fail) => Err("failed (test)".into()),
        // As when Loomfox stops: nothing after this runs, and the lock is let go.
        Some(Go::Stop) => std::panic::resume_unwind(Box::new(Stopped)),
    }
}

/// A replayed change gives up on a held lock soon: the driver holds it when it should fail.
pub(super) fn lock_wait() -> std::time::Duration {
    if LINK.with_borrow(Option::is_some) { std::time::Duration::from_millis(5) } else { LOCK_WAIT }
}

impl Actor {
    fn start(run: impl FnOnce() -> Result<(), String> + Send + 'static) -> Self {
        let (events, seen) = std::sync::mpsc::channel();
        let (go, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            LINK.set(Some(Link { events: events.clone(), go: told }));
            // A stopped change ends here, and says nothing.
            if let Ok(result) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
                let _ = events.send(Event::Ended(result));
            }
        });
        Self { events: seen, go }
    }

    /// Where it is now, or how it ended. None once stopped.
    fn wait(&self) -> Option<Event> {
        match self.events.recv_timeout(std::time::Duration::from_secs(60)) {
            Ok(event) => Some(event),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("a replayed change hangs"),
        }
    }
}

impl At {
    fn step(self) -> Step {
        match self {
            At::TakeBack => Step::TakeBack,
            At::MarkFirst | At::MarkLocked | At::MarkPrivate => Step::Mark,
            At::Lock => Step::Lock,
            At::DeleteKey | At::DeleteKeyAgain => Step::DeleteKey,
            At::DeleteList | At::DeleteListAgain => Step::DeleteList,
            At::Sweep | At::SweepAgain => Step::Sweep,
            At::Decide => Step::Decide,
            At::Relock => Step::Relock,
            At::Count => Step::Count,
            At::MakePrivate => Step::MakePrivate,
            At::Flush => Step::Flush,
            At::Unmark => Step::Unmark,
            At::Leave => Step::Leave,
            At::ReadFolder => Step::ReadFolder,
            At::ReadMark => Step::ReadMark,
            At::ReadKey => Step::ReadKey,
            At::ReadList => Step::ReadList,
            At::Ready => Step::Ready,
            At::WriteList => Step::WriteList,
            At::WriteKey => Step::WriteKey,
            At::Done | At::Error | At::Stopped => unreachable!("{self:?} is no step"),
        }
    }
}

/// A real `bridge/` holding what a [`State`] says.
struct Real {
    dir: PathBuf,
    key: String,
    list: String,
}

impl Real {
    fn set(&self, folder: Folder) {
        #[cfg(unix)]
        std::fs::set_permissions(&self.dir, std::os::unix::fs::PermissionsExt::from_mode(mode(folder))).unwrap();
        #[cfg(not(unix))]
        assert_eq!(folder, PRIVATE);
    }

    /// The folder, the files and who is let in are as the model says.
    fn assert_is(&self, s: &State, path: &[Action]) {
        #[cfg(unix)]
        {
            let now = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&self.dir).unwrap().permissions()) & 0o777;
            assert_eq!(now, mode(s.folder), "the folder's mode ({now:o}), after {path:?}");
        }
        let old = Store::new(self.dir.clone()).find(&[7u8; 32]).is_some();
        assert_eq!(old, s.trusted() && s.list & OLD != 0, "the old phone is let in, after {path:?}");
        if !s.folder.enter {
            self.set(PRIVATE);
        }
        let read = |name: &str| std::fs::read_to_string(self.dir.join(name)).ok();
        let key = read(KEY_FILE).map(|key| if key == self.key { Key::Old } else { Key::New });
        let list = read(PHONES_FILE).map_or(0, |list| [(OLD, 7u8), (NEW, 8)].iter().filter(|(_, phone)| list.contains(&hex(&[*phone; 32]))).map(|(bit, _)| bit).sum());
        let mark = self.dir.join(RESET_FILE).exists();
        self.set(s.folder);
        assert_eq!((mark, key, list), (s.mark, s.key, s.list), "the mark, the key and the list, after {path:?}");
    }
}

#[cfg(unix)]
fn mode(folder: Folder) -> u32 {
    let yours = if folder.enter { 0o500 } else { 0o400 } | if folder.write { 0o200 } else { 0 };
    yours | if folder.others { 0o055 } else { 0 } | if folder.others_write { 0o022 } else { 0 }
}

/// Runs `path` on real files, each Loomfox a [`Store`] of its own on its own thread, and compares
/// the two after every step. What can fail for real does: a folder that can't be written in for a
/// moment (on Unix), a lock someone else holds. The rest is told to fail.
fn replay(model: &Pairs, path: &[Action]) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("bridge");
    Store::new(dir.clone()).add(&[7u8; 32], "Old").unwrap();
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let real = Real { key: read(KEY_FILE), list: read(PHONES_FILE), dir: dir.clone() };
    real.set(model.folder);
    let mut s = model.init_states()[0];
    let reset = |on: bool| {
        let store = Store::new(dir.clone());
        on.then(|| Actor::start(move || store.reset()))
    };
    let pairing = Store::new(dir.clone());
    let actors = [reset(true), reset(model.second), model.pairing.then(|| Actor::start(move || pairing.add(&[8u8; 32], "New").map(|_| ())))];
    let arrived = |actor: &Actor, (at, says): (At, bool), path: &[Action]| match actor.wait() {
        Some(Event::At(step)) => assert!(at < At::Done && at.step() == step, "store.rs is at {step:?}, the model at {at:?}, after {path:?}"),
        Some(Event::Ended(result)) => match at {
            At::Done => assert_eq!(result, Ok(()), "after {path:?}"),
            At::Error => assert_eq!(result.unwrap_err().ends_with(STILL_PAIRED), says, "whether it says phones may still be let in, after {path:?}"),
            _ => assert_eq!(at, At::Stopped, "store.rs ended with {result:?}, after {path:?}"),
        }
        None => assert_eq!(at, At::Stopped, "after {path:?}"),
    };
    let at = |s: &State, who: Who| match who {
        Who::A => (s.a.at, s.a.says),
        Who::B => (s.b.at, s.b.says),
        Who::Pairing => (s.p.at, false),
    };
    for who in [Who::A, Who::B, Who::Pairing] {
        if let Some(actor) = &actors[who as usize] {
            arrived(actor, at(&s, who), &[]);
        }
    }
    for (n, action) in path.iter().enumerate() {
        let done = &path[..=n];
        let next = model.next_state(&s, *action).unwrap();
        match *action {
            Action::OtherDeletesMark => std::fs::remove_file(dir.join(RESET_FILE)).unwrap(),
            Action::OtherPutsKeyBack => write_private(&dir.join(KEY_FILE), &real.key).unwrap(),
            Action::OtherPutsListBack => write_private(&dir.join(PHONES_FILE), &real.list).unwrap(),
            Action::OtherDeletesLock => std::fs::remove_file(dir.join(LOCK_FILE)).unwrap(),
            Action::Step(who, step, outcome) => {
                let actor = actors[who as usize].as_ref().unwrap();
                let fails = outcome == Outcome::Fails;
                // The folder or the lock makes it fail by itself, or is made to here.
                let writes = matches!(step.step(), Step::Mark | Step::DeleteKey | Step::DeleteList | Step::Unmark | Step::WriteList | Step::WriteKey);
                let shut = fails && writes && cfg!(unix);
                let held = (fails && matches!(step, At::Lock | At::Relock) && s.folder.enter && s.lock.is_none()).then(|| {
                    Lock::take(&dir).unwrap()
                });
                if shut {
                    real.set(Folder { write: false, ..s.folder });
                }
                actor
                    .go
                    .send(match outcome {
                        Outcome::Stops => Go::Stop,
                        Outcome::Fails if !shut && !matches!(step, At::Lock | At::Relock) => Go::Fail,
                        _ => Go::On,
                    })
                    .unwrap();
                arrived(actor, at(&next, who), done);
                drop(held);
                if shut {
                    real.set(next.folder);
                }
            },
        }
        s = next;
        real.assert_is(&s, done);
    }
    // Let go of the threads still waiting at a step, then make the folder deletable.
    drop(actors);
    real.set(PRIVATE);
}

/// Paths through `model` from start to end: of many walks, each one that takes a step (or fails
/// at it, or stops before it) with the folder open or not, marked or not, and with a key or not,
/// as no walk before it did.
fn paths(model: &Pairs) -> Vec<Vec<Action>> {
    const WALKS: usize = 20_000;
    let mut covered = std::collections::HashSet::new();
    // Not random: the same walks every time.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut pick = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 33) as usize % n
    };
    (0..WALKS)
        .filter_map(|_| {
            let (mut s, mut path, mut new) = (model.init_states()[0], Vec::new(), false);
            loop {
                let mut actions = Vec::new();
                model.actions(&s, &mut actions);
                // A stop ends a Loomfox, so they are kept few or no walk gets far.
                if pick(12) != 0 {
                    actions.retain(|action| !matches!(action, Action::Step(_, _, Outcome::Stops)));
                }
                if actions.is_empty() {
                    break;
                }
                // Mostly what works, so that later steps are reached too.
                let works: Vec<Action> = actions.iter().copied().filter(|action| matches!(action, Action::Step(_, _, Outcome::Works))).collect();
                let from = if works.is_empty() || pick(4) == 0 { &actions } else { &works };
                let action = from[pick(from.len())];
                new |= covered.insert((action, s.folder.others, s.mark, s.key.is_some()));
                s = model.next_state(&s, action).unwrap();
                path.push(action);
            }
            new.then_some(path)
        })
        .collect()
}

/// The model against the code: the same steps, in the same order, with the same outcome.
#[test]
fn the_store_does_what_the_model_says() {
    let reached: Arc<[AtomicU64; 3]> = Default::default();
    // What a full search of the same models reaches: a private folder alone (Windows) leaves out
    // what only another user can bring about.
    let wanted: Arc<[AtomicU64; 3]> = Default::default();
    let start = std::time::Instant::now();
    let mut runs = Vec::new();
    for folder in FOLDERS.into_iter().filter(|folder| cfg!(unix) || *folder == PRIVATE) {
        // One reset alone from every folder; with the others in between, from the two extremes.
        let alone = Pairs { second: false, pairing: false, ..pairs(folder) };
        let together = [PRIVATE, OPEN_TO_CHANGE].contains(&folder).then(|| pairs(folder));
        for model in std::iter::once(alone).chain(together) {
            broken(Pairs { reached: wanted.clone(), ..model.clone() });
            let model = Pairs { reached: reached.clone(), ..model };
            runs.extend(paths(&Pairs { reached: Default::default(), ..model.clone() }).into_iter().map(|path| (model.clone(), path)));
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                while let Some((model, path)) = runs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    replay(model, path);
                }
            });
        }
    });
    report(&format!("{} paths replayed in {:?}", runs.len(), start.elapsed()));
    for (outcome, (got, want)) in [Outcome::Works, Outcome::Fails, Outcome::Stops].iter().zip(reached.iter().zip(wanted.iter())) {
        let (got, want) = (got.load(Ordering::Relaxed), want.load(Ordering::Relaxed));
        assert_eq!(got, want, "{outcome:?}: the steps replayed (bits, in the order of `At`): {got:b}, wanted {want:b}");
    }
}
