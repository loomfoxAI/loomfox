//! Filtering and ranking for the "+" menu's search: open tabs, agents, menu commands and files.

/// What a result is, in the order groups are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Tabs,
    Agents,
    /// The project's designs, to open as a Design tab.
    Designs,
    /// Menu bar commands that apply now.
    Commands,
    Files,
}

impl Group {
    pub fn heading(self) -> &'static str {
        match self {
            Group::Tabs => "Open tabs",
            Group::Agents => "Agents",
            Group::Designs => "Designs",
            Group::Commands => "Commands",
            Group::Files => "Files",
        }
    }

    /// The most rows a group shows.
    fn limit(self) -> usize {
        match self {
            Group::Tabs => 5,
            Group::Agents => 6,
            Group::Designs => 5,
            Group::Commands => 6,
            Group::Files => 8,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub group: Group,
    /// What is matched and shown.
    pub label: String,
    /// A second, dimmer line part (a worktree, a folder). Matched with less weight.
    pub detail: String,
    /// Index into the caller's own list for this group.
    pub index: usize,
}

/// How well `query` matches `text`, case-insensitive; `None` when it doesn't. Exact beats
/// prefix, prefix beats the start of a word (after space, `/`, `-`, `_` or `.`), that beats
/// anywhere inside, and letters in order with gaps come last.
pub fn score(query: &str, text: &str) -> Option<u32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let text = text.to_lowercase();
    if text == query {
        return Some(1000);
    }
    if text.starts_with(&query) {
        return Some(800);
    }
    let boundary = |at: usize| text[..at].ends_with([' ', '/', '-', '_', '.']);
    let mut found = None;
    for (at, _) in text.match_indices(&query) {
        if boundary(at) {
            return Some(600);
        }
        found.get_or_insert(400);
    }
    if found.is_some() {
        return found;
    }
    // Letters in order: fewer skipped characters scores higher.
    let mut chars = text.chars();
    let mut skipped = 0u32;
    for wanted in query.chars() {
        loop {
            match chars.next() {
                Some(ch) if ch == wanted => break,
                Some(_) => skipped += 1,
                None => return None,
            }
        }
    }
    Some(200u32.saturating_sub(skipped.min(199)))
}

/// The candidates that match `query`, grouped (tabs, agents, files), best first in each group,
/// shorter labels first on ties, each group capped.
pub fn rank(query: &str, candidates: &[Candidate]) -> Vec<Candidate> {
    let mut scored: Vec<(u32, &Candidate)> = candidates
        .iter()
        .filter_map(|candidate| {
            let label = score(query, &candidate.label);
            // The detail counts for a quarter, and only as a whole substring: letters scattered
            // over a folder path match nearly anything.
            let detail = score(query, &candidate.detail).filter(|score| *score >= 400).map(|score| score / 4);
            label.max(detail).map(|score| (score, candidate))
        })
        .collect();
    scored.sort_by(|(a_score, a), (b_score, b)| {
        a.group.cmp(&b.group).then(b_score.cmp(a_score)).then(a.label.len().cmp(&b.label.len()))
    });
    let mut out: Vec<Candidate> = Vec::new();
    for (_, candidate) in scored {
        if out.iter().filter(|kept| kept.group == candidate.group).count() < candidate.group.limit() {
            out.push(candidate.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(group: Group, label: &str, detail: &str, index: usize) -> Candidate {
        Candidate { group, label: label.into(), detail: detail.into(), index }
    }

    #[test]
    fn scores_exact_prefix_word_substring_subsequence() {
        assert_eq!(score("codex", "Codex"), Some(1000));
        assert_eq!(score("cla", "Claude Code"), Some(800));
        assert_eq!(score("code", "Claude Code"), Some(600));
        assert_eq!(score("auth", "fix-auth-redirect"), Some(600));
        assert_eq!(score("ode", "Codex"), Some(400));
        let gappy = score("cc", "Claude Code").unwrap();
        assert!(gappy < 400 && gappy > 0);
        assert_eq!(score("zz", "Claude Code"), None);
        assert_eq!(score("  ", "anything"), Some(0));
    }

    #[test]
    fn ranks_within_groups_and_keeps_group_order() {
        let candidates = vec![
            candidate(Group::Files, "server.js", "booking/repo", 0),
            candidate(Group::Agents, "Codex", "codex", 0),
            candidate(Group::Agents, "Claude Code", "claude", 1),
            candidate(Group::Tabs, "zsh", "kit/booking-calendar", 0),
            candidate(Group::Files, "company.toml", "", 1),
            candidate(Group::Agents, "Gemini CLI", "gemini", 2),
        ];
        let labels = |query: &str| rank(query, &candidates).into_iter().map(|c| c.label).collect::<Vec<_>>();
        // "co": Codex (prefix) before Claude Code (word start); files after agents.
        assert_eq!(labels("co"), ["Codex", "Claude Code", "company.toml"]);
        // A tab found through its worktree comes first, as tabs lead.
        assert_eq!(labels("booking")[0], "zsh");
        assert!(labels("booking").contains(&"server.js".to_string()));
        assert!(labels("qqq").is_empty());
        // "kc" is only scattered over "kit/booking-calendar": no match.
        assert_eq!(labels("kc"), Vec::<String>::new());
    }

    #[test]
    fn caps_each_group() {
        let candidates: Vec<Candidate> =
            (0..20).map(|ix| candidate(Group::Files, &format!("note-{ix}.md"), "", ix)).collect();
        assert_eq!(rank("note", &candidates).len(), 8);
        assert_eq!(rank("note", &candidates)[0].label, "note-0.md");
    }
}
