//! What a test command's output says: its suites, each test that passed or failed (with what it
//! said), and the stack trace of the first failure. Read narrowly, from three runners' own output
//! (`cargo test`, Jest or Vitest, pytest); any other output is no test run ([`parse`] gives
//! None), and the chat shows it as a plain command.

/// The runner whose output it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runner {
    Cargo,
    /// Jest or Vitest.
    Js,
    Pytest,
}

/// One test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Case {
    pub name: String,
    pub passed: bool,
    /// What a failed test said ("Expected balance 1500, received undefined").
    pub message: Option<String>,
}

/// A file or module of tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suite {
    pub name: String,
    pub cases: Vec<Case>,
    /// Tests it ran when its tests aren't listed one by one (a passing Vitest file).
    pub count: usize,
    pub failed: usize,
}

/// A line of a stack trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The function, when the line names one.
    pub function: Option<String>,
    /// Where: `src/payments/refund.ts:42`.
    pub location: String,
    /// A frame inside the runner, the language's runtime or a dependency.
    pub framework: bool,
}

/// The first failure's error and where it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    /// `TypeError: Cannot read properties of undefined (reading 'balance')`.
    pub error: String,
    pub frames: Vec<Frame>,
}

/// A test run, as its output says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub runner: Runner,
    pub passed: usize,
    pub failed: usize,
    pub suites: Vec<Suite>,
    pub trace: Option<Trace>,
}

impl Run {
    pub fn total(&self) -> usize {
        self.passed + self.failed
    }
}

/// The test run in `output`, when it is one of the runners' own (their summary line), else None.
pub fn parse(output: &str) -> Option<Run> {
    let output = strip_ansi(output);
    cargo(&output).or_else(|| js(&output)).or_else(|| pytest(&output))
}

/// `output` without terminal colour codes.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The number before `word` in `text` ("4 passed" → 4).
fn count_before(text: &str, word: &str) -> Option<usize> {
    let at = text.find(word)?;
    text[..at].trim_end().rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

// ---- cargo test ----

/// `test result: ok. 4 passed; 1 failed; …`, with `test a::b ... ok` lines.
fn cargo(output: &str) -> Option<Run> {
    let mut passed = 0;
    let mut failed = 0;
    let mut summary = false;
    let mut suites: Vec<Suite> = Vec::new();
    for line in output.lines() {
        let line = line.trim_end();
        if let Some(rest) = line.strip_prefix("test result: ") {
            summary = true;
            passed += count_before(rest, " passed").unwrap_or(0);
            failed += count_before(rest, " failed").unwrap_or(0);
            continue;
        }
        let Some(rest) = line.strip_prefix("test ") else { continue };
        let Some((name, verdict)) = rest.rsplit_once(" ... ") else { continue };
        let ok = match verdict.trim() {
            "ok" => true,
            "FAILED" => false,
            _ => continue,
        };
        let (suite, case) = name.rsplit_once("::").unwrap_or(("tests", name));
        add_case(&mut suites, suite, Case { name: case.to_string(), passed: ok, message: None });
    }
    if !summary {
        return None;
    }
    // What each failed test said: its `---- name stdout ----` section.
    let mut trace = None;
    let lines: Vec<&str> = output.lines().collect();
    for (ix, line) in lines.iter().enumerate() {
        let Some(name) = line.strip_prefix("---- ").and_then(|rest| rest.strip_suffix(" stdout ----")) else { continue };
        let said: Vec<&str> = lines[ix + 1..].iter().take_while(|line| !line.starts_with("---- ") && !line.starts_with("failures:")).copied().collect();
        // `thread '…' panicked at src/x.rs:3:5:` then the message.
        let panic = said.iter().position(|line| line.contains("panicked at"));
        let message = panic
            .map(|at| said[at + 1..].iter().take_while(|line| !line.trim().is_empty() && !line.starts_with("note:")).map(|line| line.trim()).collect::<Vec<_>>().join("\n"))
            .filter(|message| !message.is_empty());
        let (suite, case) = name.rsplit_once("::").unwrap_or(("tests", name));
        if let Some(found) = suites.iter_mut().find(|known| known.name == suite).and_then(|suite| suite.cases.iter_mut().find(|known| known.name == case)) {
            found.message = message.clone();
        }
        if trace.is_none()
            && let Some(at) = panic
        {
            let location = said[at].split("panicked at ").nth(1).unwrap_or_default().trim_end_matches(':').trim().to_string();
            let error = message.clone().unwrap_or_else(|| "panicked".to_string());
            let frames = if location.is_empty() { Vec::new() } else { vec![Frame { function: Some(case.to_string()), location, framework: false }] };
            trace = Some(Trace { error: error.lines().next().unwrap_or_default().to_string(), frames });
        }
    }
    Some(Run { runner: Runner::Cargo, passed, failed, suites, trace })
}

fn add_case(suites: &mut Vec<Suite>, suite: &str, case: Case) {
    let failed = !case.passed;
    match suites.iter_mut().find(|known| known.name == suite) {
        Some(known) => {
            known.cases.push(case);
            known.count += 1;
            known.failed += usize::from(failed);
        },
        None => suites.push(Suite { name: suite.to_string(), cases: vec![case], count: 1, failed: usize::from(failed) }),
    }
}

// ---- Jest and Vitest ----

/// Jest's `Tests:       1 failed, 4 passed, 5 total` or Vitest's ` Tests  1 failed | 4 passed (5)`.
fn js(output: &str) -> Option<Run> {
    let summary = output.lines().map(str::trim).find(|line| (line.starts_with("Tests:") || line.starts_with("Tests ")) && (line.contains(" passed") || line.contains(" failed")))?;
    let passed = count_before(summary, " passed").unwrap_or(0);
    let failed = count_before(summary, " failed").unwrap_or(0);
    let mut suites: Vec<Suite> = Vec::new();
    let mut current: Option<usize> = None;
    let mut message_for: Option<(usize, usize)> = None;
    for raw in output.lines() {
        let line = raw.trim();
        // A file: Jest's `PASS src/a.test.ts` / `FAIL …`, Vitest's ` ✓ src/a.test.ts (3)` / ` ❯ …`.
        let file = line
            .strip_prefix("PASS ")
            .or_else(|| line.strip_prefix("FAIL "))
            // Vitest's `FAIL  file > test` heads a failure's details, not a file's tests.
            .filter(|rest| !rest.contains(" > "))
            .map(|rest| (rest.trim(), None))
            .or_else(|| {
                let rest = line.strip_prefix("✓ ").or_else(|| line.strip_prefix("❯ ")).or_else(|| line.strip_prefix("× "))?;
                let (name, count) = rest.rsplit_once(" (")?;
                let count = count.split(|c: char| !c.is_ascii_digit()).next()?.parse::<usize>().ok()?;
                is_test_file(name).then_some((name.trim(), Some(count)))
            })
            .filter(|(name, _)| is_test_file(name.split_whitespace().next().unwrap_or_default()));
        if let Some((name, count)) = file {
            let name = name.split_whitespace().next().unwrap_or(name).to_string();
            current = Some(suites.len());
            let failed_file = line.starts_with("FAIL ") || line.starts_with("❯ ") || line.starts_with("× ");
            suites.push(Suite { name, cases: Vec::new(), count: count.unwrap_or(0), failed: usize::from(failed_file && count.is_none()) });
            message_for = None;
            continue;
        }
        let Some(at) = current else { continue };
        // A test under its file: `✓ name (5 ms)`, `✕ name`, `× name`.
        let case = line
            .strip_prefix("✓ ")
            .or_else(|| line.strip_prefix("√ "))
            .map(|name| (name, true))
            .or_else(|| line.strip_prefix("✕ ").or_else(|| line.strip_prefix("× ")).or_else(|| line.strip_prefix("✗ ")).map(|name| (name, false)));
        if let Some((name, passed)) = case
            && raw.starts_with("  ")
        {
            let name = name.rsplit_once(" (").filter(|(_, rest)| rest.ends_with("ms)") || rest.ends_with("s)")).map_or(name, |(name, _)| name).trim();
            let suite = &mut suites[at];
            suite.cases.push(Case { name: name.to_string(), passed, message: None });
            if suite.count < suite.cases.len() {
                suite.count = suite.cases.len();
            }
            if !passed {
                suite.failed = suite.cases.iter().filter(|case| !case.passed).count();
                message_for = Some((at, suite.cases.len() - 1));
            } else {
                message_for = None;
            }
            continue;
        }
        // Vitest's `→ Expected …` under a failed test.
        if let Some(said) = line.strip_prefix("→ ")
            && let Some((suite, case)) = message_for
        {
            suites[suite].cases[case].message.get_or_insert_with(|| said.trim().to_string());
        }
    }
    let trace = js_trace(output);
    // Jest's message: the first `Expected`/`Received` lines of the failure's details.
    if let Some(message) = output.lines().map(str::trim).find(|line| line.starts_with("Expected") || line.starts_with("expected")) {
        for suite in &mut suites {
            for case in suite.cases.iter_mut().filter(|case| !case.passed) {
                case.message.get_or_insert_with(|| message.to_string());
            }
        }
    }
    Some(Run { runner: Runner::Js, passed, failed, suites, trace })
}

fn is_test_file(name: &str) -> bool {
    [".test.", ".spec."].iter().any(|mark| name.contains(mark))
}

/// The first `SomethingError: …` line and the frames after it: Jest's `at fn (file:line:col)`,
/// Vitest's `❯ fn file:line:col`.
fn js_trace(output: &str) -> Option<Trace> {
    let lines: Vec<&str> = output.lines().map(str::trim).collect();
    let at = lines.iter().position(|line| is_error_line(line))?;
    let error = lines[at].to_string();
    let mut frames = Vec::new();
    for line in &lines[at + 1..] {
        let frame = if let Some(rest) = line.strip_prefix("at ") {
            Some(match rest.rsplit_once(" (") {
                Some((function, location)) => (Some(function.to_string()), location.trim_end_matches(')').to_string()),
                None => (None, rest.to_string()),
            })
        } else {
            line.strip_prefix("❯ ").map(|rest| match rest.rsplit_once(' ') {
                Some((function, location)) if location.contains(':') => (Some(function.to_string()), location.to_string()),
                _ => (None, rest.to_string()),
            })
        };
        match frame {
            Some((function, location)) => {
                let framework = location.contains("node_modules") || location.starts_with("node:") || location.contains("internal/");
                frames.push(Frame { function, location: drop_column(&location), framework });
            },
            // The frames end at the first other line once some came.
            None if !frames.is_empty() => break,
            None => {},
        }
    }
    Some(Trace { error, frames })
}

fn is_error_line(line: &str) -> bool {
    let Some((name, _)) = line.split_once(": ") else { return false };
    !name.contains(' ') && name.ends_with("Error") && name.chars().next().is_some_and(char::is_uppercase)
}

/// `src/a.ts:42:18` → `src/a.ts:42`.
fn drop_column(location: &str) -> String {
    let mut parts: Vec<&str> = location.rsplitn(3, ':').collect();
    if parts.len() == 3 && parts[0].chars().all(|c| c.is_ascii_digit()) && parts[1].chars().all(|c| c.is_ascii_digit()) {
        parts.remove(0);
        parts.reverse();
        return parts.join(":");
    }
    location.to_string()
}

// ---- pytest ----

/// `==== 1 failed, 4 passed in 0.12s ====`, with `-v` lines (`tests/a.py::test_x PASSED`) or the
/// short summary's `FAILED tests/a.py::test_x - AssertionError: …`.
fn pytest(output: &str) -> Option<Run> {
    let summary = output.lines().map(str::trim).rfind(|line| line.starts_with('=') && line.ends_with('=') && line.contains(" in ") && (line.contains(" passed") || line.contains(" failed")))?;
    let passed = count_before(summary, " passed").unwrap_or(0);
    let failed = count_before(summary, " failed").unwrap_or(0);
    let mut suites: Vec<Suite> = Vec::new();
    for line in output.lines().map(str::trim) {
        // `-v`: `tests/test_pay.py::test_refund PASSED [ 50%]`.
        let verbose = line.split_once(' ').and_then(|(id, rest)| {
            let verdict = rest.split_whitespace().next()?;
            let passed = match verdict {
                "PASSED" => true,
                "FAILED" => false,
                _ => return None,
            };
            id.contains("::").then_some((id, passed))
        });
        if let Some((id, passed)) = verbose {
            let (file, case) = id.split_once("::").unwrap_or((id, id));
            if !suites.iter().any(|suite| suite.name == file && suite.cases.iter().any(|known| known.name == case)) {
                add_case(&mut suites, file, Case { name: case.to_string(), passed, message: None });
            }
            continue;
        }
        // The short summary: `FAILED tests/test_pay.py::test_refund - AssertionError: …`.
        if let Some(rest) = line.strip_prefix("FAILED ") {
            let (id, message) = rest.split_once(" - ").map_or((rest, None), |(id, message)| (id, Some(message.trim().to_string())));
            let (file, case) = id.split_once("::").unwrap_or((id, id));
            match suites.iter_mut().find(|suite| suite.name == file).and_then(|suite| suite.cases.iter_mut().find(|known| known.name == case)) {
                Some(known) => known.message = message,
                None => add_case(&mut suites, file, Case { name: case.to_string(), passed: false, message }),
            }
        }
    }
    Some(Run { runner: Runner::Pytest, passed, failed, suites, trace: pytest_trace(output) })
}

/// The first failure's frames (`src/pay.py:10: in refund`, last `src/pay.py:12: KeyError`) and its
/// `E   …` error line.
fn pytest_trace(output: &str) -> Option<Trace> {
    let lines: Vec<&str> = output.lines().collect();
    let start = lines.iter().position(|line| line.trim_start().starts_with('_') && line.trim_end().ends_with('_') && line.contains(' '))?;
    let mut frames = Vec::new();
    let mut error = None;
    for line in &lines[start + 1..] {
        let line = line.trim_end();
        if line.starts_with('_') || line.starts_with('=') {
            break;
        }
        if let Some(said) = line.strip_prefix("E ") {
            error.get_or_insert_with(|| said.trim().to_string());
            continue;
        }
        // `path.py:10: in function` or `path.py:12: KeyError`.
        if let Some((file, rest)) = line.split_once(".py:")
            && !file.contains(' ')
            && let Some((number, what)) = rest.split_once(": ")
            && number.chars().all(|c| c.is_ascii_digit())
        {
            let location = format!("{file}.py:{number}");
            let function = what.strip_prefix("in ").map(str::to_string);
            let framework = location.contains("site-packages") || location.contains("/_pytest/") || location.contains("lib/python");
            frames.push(Frame { function, location, framework });
        }
    }
    let error = error?;
    Some(Trace { error, frames })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARGO: &str = "\
   Compiling shop v0.4.2
    Finished `test` profile in 6.1s
     Running unittests src/lib.rs (target/debug/deps/shop-1)

running 3 tests
test gift_card::issues_fixed_amounts ... ok
test checkout::applies_gift_card ... ok
test checkout::splits_card_and_balance ... FAILED

failures:

---- checkout::splits_card_and_balance stdout ----

thread 'checkout::splits_card_and_balance' panicked at src/checkout.rs:88:9:
assertion `left == right` failed
  left: 1500
 right: 2500
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

failures:
    checkout::splits_card_and_balance

test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
";

    #[test]
    fn cargo_test_output_is_its_tests_by_module() {
        let run = parse(CARGO).unwrap();
        assert_eq!((run.runner, run.passed, run.failed), (Runner::Cargo, 2, 1));
        let names: Vec<(&str, usize, usize)> = run.suites.iter().map(|suite| (suite.name.as_str(), suite.count, suite.failed)).collect();
        assert_eq!(names, [("gift_card", 1, 0), ("checkout", 2, 1)]);
        let failed = &run.suites[1].cases[1];
        assert_eq!(failed.name, "splits_card_and_balance");
        assert_eq!(failed.message.as_deref(), Some("assertion `left == right` failed\nleft: 1500\nright: 2500"));
        let trace = run.trace.unwrap();
        assert_eq!(trace.error, "assertion `left == right` failed");
        assert_eq!(trace.frames, [Frame { function: Some("splits_card_and_balance".into()), location: "src/checkout.rs:88:9".into(), framework: false }]);
    }

    #[test]
    fn a_passing_cargo_run_has_no_trace() {
        let run = parse("running 1 test\ntest a::b ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored\n").unwrap();
        assert_eq!((run.passed, run.failed, run.trace), (1, 0, None));
    }

    #[test]
    fn vitest_output_is_its_files_tests_and_trace() {
        let output = "\
 ✓ src/cart.test.ts (3)
 ❯ src/payment.test.ts (2)
   ✓ charges a gift card
   × refunds a partial gift card
     → Expected balance 1500, received undefined

 FAIL  src/payment.test.ts > refunds a partial gift card
TypeError: Cannot read properties of undefined (reading 'balance')
 ❯ refundPartial src/payments/refund.ts:42:18
 ❯ applyGiftCard src/payments/giftcard.ts:118:9
 ❯ runTest node_modules/@vitest/runner/dist/index.js:781:11

 Test Files  1 failed | 1 passed (2)
      Tests  1 failed | 4 passed (5)
";
        let run = parse(output).unwrap();
        assert_eq!((run.runner, run.passed, run.failed, run.total()), (Runner::Js, 4, 1, 5));
        assert_eq!(run.suites.len(), 2);
        assert_eq!((run.suites[0].name.as_str(), run.suites[0].count, run.suites[0].failed), ("src/cart.test.ts", 3, 0));
        let payment = &run.suites[1];
        assert_eq!((payment.count, payment.failed), (2, 1));
        assert_eq!(payment.cases[1].message.as_deref(), Some("Expected balance 1500, received undefined"));
        let trace = run.trace.unwrap();
        assert_eq!(trace.error, "TypeError: Cannot read properties of undefined (reading 'balance')");
        assert_eq!(trace.frames.len(), 3);
        assert_eq!(trace.frames[0], Frame { function: Some("refundPartial".into()), location: "src/payments/refund.ts:42".into(), framework: false });
        assert!(trace.frames[2].framework);
    }

    #[test]
    fn jest_output_is_its_files_tests_and_trace() {
        let output = "\
PASS src/cart.test.ts
FAIL src/payment.test.ts
  gift cards
    ✓ charges a gift card (5 ms)
    ✕ refunds a partial gift card (3 ms)

  ● gift cards › refunds a partial gift card

    TypeError: Cannot read properties of undefined (reading 'balance')

      at refundPartial (src/payments/refund.ts:42:18)
      at Object.<anonymous> (src/payment.test.ts:20:5)
      at Promise.then.completed (node_modules/jest-circus/build/utils.js:298:28)

Test Suites: 1 failed, 1 passed, 2 total
Tests:       1 failed, 4 passed, 5 total
";
        let run = parse(output).unwrap();
        assert_eq!((run.passed, run.failed), (4, 1));
        assert_eq!(run.suites[1].name, "src/payment.test.ts");
        assert_eq!(run.suites[1].cases.iter().map(|case| (case.name.as_str(), case.passed)).collect::<Vec<_>>(), [("charges a gift card", true), ("refunds a partial gift card", false)]);
        let trace = run.trace.unwrap();
        assert_eq!(trace.frames.iter().map(|frame| frame.framework).collect::<Vec<_>>(), [false, false, true]);
        assert_eq!(trace.frames[0].location, "src/payments/refund.ts:42");
    }

    #[test]
    fn pytest_output_is_its_files_tests_and_trace() {
        let output = "\
tests/test_cart.py::test_total PASSED                       [ 33%]
tests/test_pay.py::test_charge PASSED                       [ 66%]
tests/test_pay.py::test_refund FAILED                       [100%]

=================================== FAILURES ===================================
_________________________________ test_refund __________________________________

    def test_refund():
>       assert refund(card, 25) == 25
tests/test_pay.py:12: in test_refund
    assert refund(card, 25) == 25
src/pay.py:40: in refund
    return card[\"balance\"] - amount
E   KeyError: 'balance'
=========================== short test summary info ============================
FAILED tests/test_pay.py::test_refund - KeyError: 'balance'
========================= 1 failed, 2 passed in 0.12s ==========================
";
        let run = parse(output).unwrap();
        assert_eq!((run.runner, run.passed, run.failed), (Runner::Pytest, 2, 1));
        assert_eq!(run.suites.iter().map(|suite| (suite.name.as_str(), suite.count, suite.failed)).collect::<Vec<_>>(), [("tests/test_cart.py", 1, 0), ("tests/test_pay.py", 2, 1)]);
        assert_eq!(run.suites[1].cases[1].message.as_deref(), Some("KeyError: 'balance'"));
        let trace = run.trace.unwrap();
        assert_eq!(trace.error, "KeyError: 'balance'");
        assert_eq!(trace.frames.iter().map(|frame| frame.location.as_str()).collect::<Vec<_>>(), ["tests/test_pay.py:12", "src/pay.py:40"]);
    }

    #[test]
    fn other_output_is_no_test_run() {
        assert_eq!(parse("Compiling shop v0.4.2\nerror[E0425]: cannot find value `x`\n"), None);
        assert_eq!(parse("Tests are fun\nall good"), None);
        assert_eq!(parse(""), None);
        // A test count in prose isn't a runner's summary.
        assert_eq!(parse("I ran the tests: 4 passed, 1 failed."), None);
    }

    #[test]
    fn colour_codes_are_read_through() {
        let run = parse("\u{1b}[32mtest a::b ... ok\u{1b}[0m\ntest result: \u{1b}[32mok\u{1b}[0m. 1 passed; 0 failed\n").unwrap();
        assert_eq!(run.passed, 1);
        assert_eq!(run.suites[0].cases[0].name, "b");
    }
}
