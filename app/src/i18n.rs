//! Which language the app speaks. The words live in `locales/en.yml` (the source) and
//! `locales/ko.yml`, compiled in by `rust_i18n::i18n!` in main.rs; call sites look them up with
//! `t!("key")`. English fills any key a language lacks.
//!
//! The language, first match wins: `LOOMFOX_LANG` (`en`, `ko`; for checks and screenshots), then
//! Settings › General › Language, then the system's preferred languages (macOS's list, in its
//! order), then English. Changing it applies at once: `t!` reads the current locale on every
//! frame, so refreshing the windows redraws them in the new language.

use serde::{Deserialize, Serialize};

/// Settings › General › Language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// The system's preferred languages decide.
    #[default]
    Automatic,
    English,
    Korean,
}

impl Language {
    pub fn is_automatic(&self) -> bool {
        *self == Language::Automatic
    }
}

/// The languages the app has words for, by locale code.
const LOCALES: [&str; 2] = ["en", "ko"];

/// Sets the language `t!` uses from the env override, the saved choice and the system's list.
pub fn apply(choice: Language) {
    let preferred: Vec<String> = sys_locale::get_locales().collect();
    let locale = resolve(std::env::var("LOOMFOX_LANG").ok().as_deref(), choice, &preferred);
    rust_i18n::set_locale(locale);
}

/// The locale code to use. `preferred` is the system's list, most preferred first ("en-KR",
/// "ko-KR", "ko_KR.UTF-8", …); its first language the app has words for wins.
pub fn resolve(env: Option<&str>, choice: Language, preferred: &[String]) -> &'static str {
    if let Some(locale) = env.and_then(supported) {
        return locale;
    }
    match choice {
        Language::English => "en",
        Language::Korean => "ko",
        Language::Automatic => preferred.iter().find_map(|tag| supported(tag)).unwrap_or("en"),
    }
}

/// "ko-KR", "ko_KR.UTF-8", "KO" → "ko"; a language the app has no words for → None.
fn supported(tag: &str) -> Option<&'static str> {
    let language = tag.split(['-', '_', '.', '@']).next()?.trim().to_ascii_lowercase();
    LOCALES.into_iter().find(|locale| *locale == language)
}

/// The Korean particles a translation writes both ways after a filled-in word ("%{who}이(가)",
/// "%{name}을(를)", "%{id}(으)로"), each cut to the one that fits the word before it. Text with
/// none comes back as it was.
pub fn particles(text: std::borrow::Cow<'_, str>) -> std::borrow::Cow<'_, str> {
    const PAIRS: [(&str, &str, &str); 5] =
        [("이(가)", "이", "가"), ("을(를)", "을", "를"), ("은(는)", "은", "는"), ("과(와)", "과", "와"), ("와(과)", "과", "와")];
    if !text.contains('(') {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut rest: &str = &text;
    'scan: while !rest.is_empty() {
        for (both, closed, open) in PAIRS {
            if let Some(after) = rest.strip_prefix(both) {
                out.push_str(if ends_closed(&out).is_some() { closed } else { open });
                rest = after;
                continue 'scan;
            }
        }
        if let Some(after) = rest.strip_prefix("(으)로") {
            // 으로 after a closed syllable, but 로 after ㄹ, as after a vowel.
            out.push_str(if ends_closed(&out).is_some_and(|rieul| !rieul) { "으로" } else { "로" });
            rest = after;
            continue;
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    std::borrow::Cow::Owned(out)
}

/// Whether `text` ends in a closed syllable (one with a final consonant), and if so whether
/// that consonant is ㄹ. Quotes and brackets are looked past. A Latin word counts as closed when
/// it ends in l, m, n or ng ("Fern" 펀, "Will" 윌), as Korean reads most names; a digit by how
/// it is read (1 일, 3 삼, 6 육, 7 칠, 8 팔, 0 영).
fn ends_closed(text: &str) -> Option<bool> {
    let last = text.trim_end_matches(|ch: char| ch.is_whitespace() || "'\"’”)]".contains(ch));
    let ch = last.chars().last()?;
    match ch {
        '가'..='힣' => {
            let final_consonant = (ch as u32 - 0xAC00) % 28;
            (final_consonant != 0).then_some(final_consonant == 8)
        },
        '1' | '7' | '8' => Some(true),
        '0' | '3' | '6' => Some(false),
        _ if ch.is_ascii_alphabetic() => match ch.to_ascii_lowercase() {
            'l' => Some(true),
            'm' | 'n' => Some(false),
            'g' if last.to_ascii_lowercase().ends_with("ng") => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// A count with its noun: `{prefix}_one` for 1, else `{prefix}_other`, given `%{count}`. English
/// says "1 skill", "3 skills"; Korean has the same words in both keys.
pub fn count(n: usize, prefix: &str) -> String {
    let key = if n == 1 { format!("{prefix}_one") } else { format!("{prefix}_other") };
    t!(&key, count = n).into()
}

/// How long `secs` is, short, in the app's language: "now", "5m", "3h", "6d", "1w", "1mo" (the
/// units of `loomfox_core::time::short_age`).
pub fn age(secs: u64) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    match secs {
        0..MINUTE => t!("time.now").into(),
        MINUTE..HOUR => t!("time.minutes", n = secs / MINUTE).into(),
        HOUR..DAY => t!("time.hours", n = secs / HOUR).into(),
        _ if secs < 7 * DAY => t!("time.days", n = secs / DAY).into(),
        _ if secs < 30 * DAY => t!("time.weeks", n = secs / (7 * DAY)).into(),
        _ => t!("time.months", n = secs / (30 * DAY)).into(),
    }
}

/// [`age`] in a sentence: "just now", "5m ago".
pub fn ago(then: u64, now: u64) -> String {
    match now.saturating_sub(then) {
        0..60 => t!("time.just_now").into(),
        secs => t!("time.ago", age = age(secs)).into(),
    }
}

/// A session's or task's state line (`TaskState::face`'s label) in the app's language. What an
/// agent wrote (a question, a reason, a command) stays as written.
pub fn state_line(state: &loomfox_core::task_state::TaskState, now: u64) -> String {
    use loomfox_core::task_state::TaskState;
    match state {
        TaskState::Queued => t!("session.state.queued").into(),
        TaskState::NoSession => t!("session.face.doing").into(),
        TaskState::Working { .. } => t!("session.state.working").into(),
        TaskState::NeedsYou { question: text, .. } | TaskState::WaitingOnYou { reason: text } => needs_you(text),
        TaskState::StoppedNoReport { .. } => t!("session.face.stopped_no_report").into(),
        TaskState::Monitoring { commands } => match commands.as_slice() {
            [one] => t!("session.face.monitoring_one", command = one).into(),
            many => t!("session.face.monitoring_many", count = many.len()).into(),
        },
        TaskState::Failed { why, .. } => t!("session.face.failed_why", why = why).into(),
        TaskState::Interrupted { since } => t!("session.face.interrupted_ago", ago = ago(*since, now)).into(),
        TaskState::Unverified { since, after_restart: true } => t!("session.face.after_restart", ago = ago(*since, now)).into(),
        TaskState::Unverified { since, after_restart: false } | TaskState::Unheard { since } => {
            t!("session.face.no_update_in", age = age(now.saturating_sub(*since))).into()
        },
        TaskState::Review => t!("session.state.review").into(),
        TaskState::Done => t!("session.state.done").into(),
        TaskState::WaitingOn { on } => t!("session.face.waiting_on", who = on).into(),
        TaskState::Paused { reason } => match reason.as_deref().map(str::trim) {
            Some("manual") => t!("session.face.paused_by_you").into(),
            Some("budget") => t!("session.face.paused_budget").into(),
            Some(reason) if !reason.is_empty() => t!("session.face.paused_why", reason = reason).into(),
            _ => t!("session.state.paused").into(),
        },
        TaskState::Idle => t!("session.face.idle_no_task").into(),
    }
}

/// "Needs you", or "Needs you: Which tone?" with the agent's question as written.
pub fn needs_you(question: &str) -> String {
    if question.is_empty() { t!("session.state.needs_you").into() } else { t!("session.face.needs_you_q", question = question).into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn list(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|tag| tag.to_string()).collect()
    }

    #[test]
    fn the_env_then_the_choice_then_the_system_decides() {
        assert_eq!(resolve(Some("ko"), Language::English, &list(&["en-US"])), "ko");
        assert_eq!(resolve(Some("ko_KR.UTF-8"), Language::Automatic, &[]), "ko");
        // An override the app has no words for is ignored.
        assert_eq!(resolve(Some("fr"), Language::Korean, &[]), "ko");
        assert_eq!(resolve(None, Language::English, &list(&["ko-KR"])), "en");
        assert_eq!(resolve(None, Language::Korean, &list(&["en-US"])), "ko");
        // Automatic: the first language in the system's list that the app speaks.
        assert_eq!(resolve(None, Language::Automatic, &list(&["fr-FR", "ko-KR", "en-US"])), "ko");
        assert_eq!(resolve(None, Language::Automatic, &list(&["en-KR", "ko-KR"])), "en");
        assert_eq!(resolve(None, Language::Automatic, &list(&["ja-JP"])), "en");
        assert_eq!(resolve(None, Language::Automatic, &[]), "en");
    }

    fn messages(locale: &str) -> BTreeMap<String, String> {
        crate::_rust_i18n_backend()
            .messages_for_locale(locale)
            .unwrap_or_default()
            .into_iter()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect()
    }

    /// `%{name}` placeholders in a string.
    fn variables(text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = text;
        while let Some(start) = rest.find("%{") {
            let after = &rest[start + 2..];
            let Some(end) = after.find('}') else { break };
            out.insert(after[..end].to_string());
            rest = &after[end + 1..];
        }
        out
    }

    #[test]
    fn every_language_has_every_key_with_the_same_variables() {
        let english = messages("en");
        assert!(english.len() > 50, "en.yml has {} keys", english.len());
        for locale in LOCALES.into_iter().filter(|locale| *locale != "en") {
            let other = messages(locale);
            let missing: Vec<&String> = english.keys().filter(|key| !other.contains_key(*key)).collect();
            let extra: Vec<&String> = other.keys().filter(|key| !english.contains_key(*key)).collect();
            assert!(missing.is_empty(), "{locale}.yml lacks {missing:?}");
            assert!(extra.is_empty(), "{locale}.yml has keys en.yml doesn't: {extra:?}");
            for (key, text) in &english {
                assert_eq!(variables(text), variables(&other[key]), "{locale}.yml `{key}` has other %{{…}} variables than en.yml");
                assert!(!other[key].trim().is_empty(), "{locale}.yml `{key}` is empty");
            }
        }
    }

    #[test]
    fn state_lines_match_the_core_in_english() {
        use loomfox_core::task_state::TaskState;
        const NOW: u64 = 1_800_000_000;
        let states = [
            TaskState::Queued,
            TaskState::Working { detail: None },
            TaskState::NeedsYou { question: "Which tone?".into(), since: NOW },
            TaskState::NeedsYou { question: String::new(), since: NOW },
            TaskState::Monitoring { commands: vec!["npm run dev".into()] },
            TaskState::Monitoring { commands: vec!["a".into(), "b".into()] },
            TaskState::Failed { why: "exit 1".into(), since: NOW },
            TaskState::Interrupted { since: NOW - 3600 },
            TaskState::Unverified { since: NOW - 7200, after_restart: true },
            TaskState::Unverified { since: NOW - 7200, after_restart: false },
            TaskState::Unheard { since: NOW - 300 },
            TaskState::Review,
            TaskState::Done,
            TaskState::WaitingOn { on: "Rae".into() },
            TaskState::Paused { reason: Some("budget".into()) },
            TaskState::Idle,
        ];
        // The locale is the whole process's and tests run in parallel: none of them sets it, so
        // it is English here.
        for state in states {
            assert_eq!(state_line(&state, NOW), state.face(NOW).label, "{state:?}");
        }
    }

    /// Code mode's files, every word of their UI in the locale files.
    const CONVERTED: [(&str, &str); 48] = [
        ("code_sidebar.rs", include_str!("shell/organisms/code_sidebar.rs")),
        ("code_mode.rs", include_str!("shell/templates/code_mode.rs")),
        ("right_panel.rs", include_str!("shell/organisms/right_panel.rs")),
        ("budgets.rs", include_str!("shell/organisms/budgets.rs")),
        ("plans.rs", include_str!("shell/organisms/plans.rs")),
        ("files_panel.rs", include_str!("shell/organisms/files_panel.rs")),
        ("pane_view.rs", include_str!("shell/organisms/pane_view.rs")),
        ("commands_menu.rs", include_str!("shell/organisms/commands_menu.rs")),
        ("add_project.rs", include_str!("shell/organisms/add_project.rs")),
        ("import_projects.rs", include_str!("shell/organisms/import_projects.rs")),
        ("clone_github.rs", include_str!("shell/organisms/clone_github.rs")),
        ("project_forms.rs", include_str!("shell/organisms/project_forms.rs")),
        ("new_worktree.rs", include_str!("shell/organisms/new_worktree.rs")),
        ("activity.rs", include_str!("shell/organisms/activity.rs")),
        ("terminal_view.rs", include_str!("shell/organisms/terminal_view.rs")),
        ("recovery.rs", include_str!("shell/organisms/recovery.rs")),
        ("notify.rs", include_str!("notify.rs")),
        ("notify_center.rs", include_str!("shell/organisms/notify_center.rs")),
        ("notify_view.rs", include_str!("shell/organisms/notify_view.rs")),
        ("companies.rs", include_str!("shell/templates/companies.rs")),
        ("company_home.rs", include_str!("shell/pages/company_home.rs")),
        ("home_work.rs", include_str!("shell/organisms/home_work.rs")),
        ("needs_you.rs", include_str!("shell/pages/needs_you.rs")),
        ("update_card.rs", include_str!("shell/organisms/update_card.rs")),
        ("task_state.rs", include_str!("shell/molecules/task_state.rs")),
        ("approval_detail.rs", include_str!("shell/pages/approval_detail.rs")),
        ("tasks_page.rs", include_str!("shell/pages/tasks_page.rs")),
        ("task_page.rs", include_str!("shell/pages/task_page.rs")),
        ("task_brief.rs", include_str!("shell/pages/task_brief.rs")),
        ("subtasks.rs", include_str!("shell/organisms/subtasks.rs")),
        ("bots.rs", include_str!("shell/pages/bots.rs")),
        ("org_chart.rs", include_str!("shell/pages/org_chart.rs")),
        ("org_side.rs", include_str!("shell/organisms/org_side.rs")),
        ("bot_page.rs", include_str!("shell/pages/bot_page.rs")),
        ("task_chat.rs", include_str!("shell/organisms/ai/task_chat.rs")),
        ("bot_edit.rs", include_str!("shell/pages/bot_edit.rs")),
        ("worker_settings.rs", include_str!("shell/organisms/worker_settings.rs")),
        ("channels.rs", include_str!("shell/pages/channels.rs")),
        ("ai/channel.rs", include_str!("shell/organisms/ai/channel.rs")),
        ("direct.rs", include_str!("shell/pages/direct.rs")),
        ("ai/dm.rs", include_str!("shell/organisms/ai/dm.rs")),
        ("task_mail.rs", include_str!("shell/organisms/task_mail.rs")),
        ("chat.rs", include_str!("shell/molecules/chat.rs")),
        ("workflow_chat.rs", include_str!("shell/organisms/workflow_chat.rs")),
        ("workflows.rs", include_str!("shell/pages/workflows.rs")),
        ("workflow_editor.rs", include_str!("shell/organisms/workflow_editor.rs")),
        ("workflow_status.rs", include_str!("shell/organisms/workflow_status.rs")),
        ("phone_helper.rs", include_str!("shell/pages/phone_helper.rs")),
    ];

    /// Literals those files may show as they are: the brand, example input and a font sample.
    // File names stay as written in every language.
    const ALLOWED: [&str; 11] =
        ["loomfox", "npm run dev", "github.com/owner/repo", "https://github.com/owner/repo", "booking-widget", "Aa", "soul.md", "MEMORY.md", "Devin", "gift-cards", "AI"];

    /// The string literal `line` passes as text at `at`, if it starts with one.
    fn literal_at(line: &str, at: usize) -> Option<&str> {
        let rest = line[at..].trim_start().strip_prefix('"')?;
        let mut escaped = false;
        for (ix, ch) in rest.char_indices() {
            match ch {
                '\\' if !escaped => escaped = true,
                '"' if !escaped => return Some(&rest[..ix]),
                _ => escaped = false,
            }
        }
        None
    }

    /// The text literals of one line: first arguments of the text setters, and the label after
    /// the id of `Button::new` / `Tooltip::new`.
    fn ui_literals(line: &str) -> Vec<&str> {
        const TEXT: [&str; 7] =
            [".child(", "MenuItem::new(", "Submenu::new(", ".placeholder(", ".title(", ".description(", ".label("];
        let mut found = Vec::new();
        for marker in TEXT {
            for (at, _) in line.match_indices(marker) {
                found.extend(literal_at(line, at + marker.len()));
            }
        }
        for marker in ["Button::new(", "Tooltip::new("] {
            for (at, _) in line.match_indices(marker) {
                let args = &line[at + marker.len()..];
                if let Some(comma) = args.find(", ") {
                    found.extend(literal_at(args, comma + 1));
                }
            }
        }
        found
    }

    #[test]
    fn code_mode_shows_no_bare_english() {
        let mut bare = Vec::new();
        for (file, source) in CONVERTED {
            // A file's tests start at `mod tests`; an earlier `#[cfg(test)]` item is not the end of its UI.
            let code = source.split("#[cfg(test)]\nmod tests").next().unwrap_or_default();
            for (ix, line) in code.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for text in ui_literals(line) {
                    let english = text.as_bytes().windows(2).any(|pair| pair.iter().all(u8::is_ascii_alphabetic));
                    if english && !ALLOWED.contains(&text) {
                        bare.push(format!("{file}:{}: {text:?}", ix + 1));
                    }
                }
            }
        }
        assert!(bare.is_empty(), "UI text not in locales/*.yml (use t!):\n{}", bare.join("\n"));
    }

    #[test]
    fn the_scan_sees_bare_text() {
        assert_eq!(ui_literals(r#"div().child("Hello").child(t!("x"))"#), ["Hello"]);
        assert_eq!(ui_literals(r#"Button::new("id", "Save").label("a \"b\"")"#), ["a \\\"b\\\"", "Save"]);
    }

    #[test]
    fn a_particle_fits_the_word_before_it() {
        let fit = |text: &str| particles(text.to_string().into()).into_owned();
        assert_eq!(fit("Fern이(가) 맡아요"), "Fern이 맡아요");
        assert_eq!(fit("Reed이(가) 맡아요"), "Reed가 맡아요");
        assert_eq!(fit("나이(가)"), "나가");
        assert_eq!(fit("작업을(를) 열어요"), "작업을 열어요");
        assert_eq!(fit("KIT-2을(를)"), "KIT-2를");
        assert_eq!(fit("KIT-3을(를)"), "KIT-3을");
        assert_eq!(fit("Paul은(는)"), "Paul은");
        assert_eq!(fit("main(으)로"), "main으로");
        assert_eq!(fit("Will(으)로"), "Will로");
        assert_eq!(fit("서울(으)로"), "서울로");
        assert_eq!(fit("집(으)로"), "집으로");
        assert_eq!(fit("“Reed”이(가)"), "“Reed”가");
        assert_eq!(fit("Fern와(과) Reed"), "Fern과 Reed");
        assert_eq!(fit("No particle (here)"), "No particle (here)");
    }

    #[test]
    fn a_key_reads_in_the_language_asked_for() {
        assert_eq!(t!("nav.code", locale = "en"), "Code");
        assert_eq!(t!("nav.code", locale = "ko"), "코드");
        assert_eq!(t!("session.state.needs_you", locale = "ko"), "확인 필요");
    }
}
