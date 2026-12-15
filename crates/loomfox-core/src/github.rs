//! Clone from GitHub's lists, read with `gh` (see [`crate::pr::gh`]): who is signed in, the
//! accounts whose repositories can be listed (yours, then your organizations') and each
//! account's repositories, most recently changed first. Also how Loomfox gets there: whether
//! gh is installed and signed in, whether the globe agreed to use that sign-in (`github = "gh"`
//! in `globe.toml`), and the one-time code `gh auth login --web` shows.


use serde::Deserialize;

/// A repository as Clone from GitHub lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    /// `owner/name`.
    pub full_name: String,
    pub description: String,
    /// Its main language, as GitHub names it.
    pub language: Option<String>,
    /// When it last changed (RFC 3339).
    pub updated: String,
    pub private: bool,
    /// The URL `git clone` takes.
    pub url: String,
    pub default_branch: Option<String>,
}

impl Repo {
    /// Its name without the owner.
    pub fn name(&self) -> &str {
        self.full_name.split_once('/').map_or(self.full_name.as_str(), |(_, name)| name)
    }

    /// Its owner: `kitsune-studio`.
    pub fn owner(&self) -> &str {
        self.full_name.split_once('/').map_or("", |(owner, _)| owner)
    }

    /// Its owner, with the slash: `kitsune-studio/`.
    pub fn owner_prefix(&self) -> &str {
        self.full_name.split_once('/').map_or("", |(owner, _)| &self.full_name[..owner.len() + 1])
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    name_with_owner: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    primary_language: Option<Named>,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    is_private: bool,
    #[serde(default)]
    url: String,
    #[serde(default)]
    default_branch_ref: Option<Named>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

/// The fields `gh repo list --json` is asked for.
pub const REPO_FIELDS: &str = "nameWithOwner,description,primaryLanguage,updatedAt,isPrivate,url,defaultBranchRef";

/// Reads `gh repo list --json` output, newest change first.
pub fn parse_repos(json: &str) -> Result<Vec<Repo>, String> {
    let listed: Vec<Listed> = serde_json::from_str(json).map_err(|error| format!("GitHub's list didn't read: {error}"))?;
    let mut repos: Vec<Repo> = listed
        .into_iter()
        .map(|repo| Repo {
            url: if repo.url.is_empty() { format!("https://github.com/{}", repo.name_with_owner) } else { repo.url },
            full_name: repo.name_with_owner,
            description: repo.description.unwrap_or_default(),
            language: repo.primary_language.map(|named| named.name).filter(|name| !name.is_empty()),
            updated: repo.updated_at,
            private: repo.is_private,
            default_branch: repo.default_branch_ref.map(|named| named.name).filter(|name| !name.is_empty()),
        })
        .collect();
    repos.sort_by(|a, b| b.updated.cmp(&a.updated));
    Ok(repos)
}

/// The repositories whose name has `query` in it (any case), those starting with it first; all
/// of them for a blank query. Order is otherwise kept.
pub fn matching<'a>(repos: &'a [Repo], query: &str) -> Vec<&'a Repo> {
    let query = query.trim().to_lowercase();
    let mut out: Vec<&Repo> = repos.iter().filter(|repo| repo.name().to_lowercase().contains(&query)).collect();
    out.sort_by_key(|repo| !repo.name().to_lowercase().starts_with(&query));
    out
}

/// What a search finds: the repositories to show first, and those that also match elsewhere.
#[derive(Debug, PartialEq, Eq)]
pub struct Found<'a> {
    pub first: Vec<&'a Repo>,
    pub elsewhere: Vec<&'a Repo>,
}

/// Searches `repos` (every account's). A plain word searches `owner`'s repositories only.
/// `org/repo` searches every account: the typed org's matches first (any org whose name starts
/// with what was typed), then the same name in the others.
pub fn search<'a>(repos: &'a [Repo], owner: &str, query: &str) -> Found<'a> {
    let query = query.trim();
    match query.split_once('/') {
        Some((org, name)) => {
            let org = org.trim().to_lowercase();
            let all = matching(repos, name);
            let (first, elsewhere) = all.into_iter().partition(|repo| !org.is_empty() && repo.owner().to_lowercase().starts_with(&org));
            Found { first, elsewhere }
        },
        None => {
            let first = matching(repos, query).into_iter().filter(|repo| repo.owner().eq_ignore_ascii_case(owner)).collect();
            Found { first, elsewhere: Vec::new() }
        },
    }
}

/// The GitHub account a company's projects come from: the owner most of their github.com
/// origins name (`owner/name` each), the first of a tie; None without any.
pub fn linked_org(origins: &[String]) -> Option<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for origin in origins {
        let Some((owner, _)) = origin.split_once('/') else { continue };
        match counts.iter_mut().find(|(seen, _)| seen.eq_ignore_ascii_case(owner)) {
            Some((_, n)) => *n += 1,
            None => counts.push((owner.to_string(), 1)),
        }
    }
    let most = counts.iter().map(|(_, n)| *n).max()?;
    counts.into_iter().find(|(_, n)| *n == most).map(|(owner, _)| owner)
}

/// Where an org's owner lets GitHub CLI (Loomfox's sign-in) see the org: the OAuth app's page
/// in the account's settings, with each org's access.
pub const GRANT_URL: &str = "https://github.com/settings/connections/applications/178c6fc778ccc68e1d6a";

fn gh(args: &[&str]) -> Result<String, String> {
    let gh = crate::pr::gh().ok_or("GitHub's command line (gh) isn't installed.")?;
    let output = crate::platform::command(gh).args(args).output().map_err(|error| format!("Couldn't run gh: {error}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if said.is_empty() { "gh failed.".into() } else { said });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Where Clone from GitHub stands with GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    /// No `gh` on this Mac.
    Missing,
    /// gh is there with no account signed in.
    SignedOut,
    /// gh is signed in as `login`, but this globe hasn't been told to use it.
    Found(String),
    /// Signed in as `login`, and the globe uses it: the lists can be read.
    Ready(String),
}

/// The state from what was found: gh installed, who it is signed in as, and the globe's consent.
pub fn access(installed: bool, login: Option<String>, consent: bool) -> Access {
    match (installed, login) {
        (false, _) => Access::Missing,
        (true, None) => Access::SignedOut,
        (true, Some(login)) if consent => Access::Ready(login),
        (true, Some(login)) => Access::Found(login),
    }
}

/// The account in `gh auth status` output for github.com ("Logged in to github.com account
/// kit-god (keyring)", or the older "Logged in to github.com as kit-god (oauth_token)").
pub fn status_login(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let rest = line.split("Logged in to github.com").nth(1)?.trim_start();
        let rest = rest.strip_prefix("account ").or_else(|| rest.strip_prefix("as "))?;
        let login = rest.split_whitespace().next()?.trim_end_matches(['.', ',']);
        (!login.is_empty()).then(|| login.to_string())
    })
}

/// The globe's consent to use gh's sign-in: `github = "gh"` in its `globe.toml`.
pub fn consented(globe: &std::path::Path) -> bool {
    crate::read_toml_str(&globe.join("globe.toml"), "github").as_deref() == Some("gh")
}

/// Use it: records the consent in the globe's `globe.toml`, keeping everything else.
pub fn consent(globe: &std::path::Path) -> Result<(), String> {
    crate::fox::set_top_level(&globe.join("globe.toml"), "github", "gh")
}

/// Who gh is signed in to github.com as (`gh auth status`, no network); None if no one.
pub fn status() -> Option<String> {
    let gh = crate::pr::gh()?;
    let output = crate::platform::command(gh).args(["auth", "status", "--hostname", "github.com"]).output().ok()?;
    let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    output.status.success().then(|| status_login(&text)).flatten()
}

/// Where Clone from GitHub stands for `globe`.
pub fn check(globe: &std::path::Path) -> Access {
    let installed = crate::pr::gh().is_some_and(|gh| crate::platform::is_executable(&gh));
    access(installed, if installed { status() } else { None }, consented(globe))
}

/// The page device sign-in uses when gh's output doesn't name one.
pub const DEVICE_URL: &str = "https://github.com/login/device";

/// The one-time code in `gh auth login --web` output ("! First copy your one-time code:
/// 1A2B-3C4D"), and the page to enter it on.
pub fn device_code(text: &str) -> Option<(String, String)> {
    let code = text.lines().find_map(|line| {
        let rest = line.split("one-time code:").nth(1)?;
        let code = rest.split_whitespace().next()?;
        code.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-').then(|| code.to_string())
    })?;
    let url = text
        .split_whitespace()
        .find(|word| word.starts_with("https://") && word.contains("/login/device"))
        .map(|word| word.trim_end_matches(['.', ',']).to_string())
        .unwrap_or_else(|| DEVICE_URL.to_string());
    Some((code, url))
}

/// The arguments Connect GitHub runs gh with.
pub const LOGIN_ARGS: [&str; 7] = ["auth", "login", "--web", "-h", "github.com", "--git-protocol", "https"];

/// What a failed clone of `url` says: for a GitHub URL git couldn't read without signing in,
/// that the repository is private; otherwise git's own words.
pub fn clone_error(url: &str, said: &str) -> String {
    let signs = ["Repository not found", "Device not configured", "could not read Username", "Authentication failed", "terminal prompts disabled", "returned error: 403", "returned error: 401"];
    if crate::pr::github_repo(url).is_some() && signs.iter().any(|sign| said.contains(sign)) {
        "This repo is private. Connect GitHub to clone it.".into()
    } else {
        said.to_string()
    }
}

/// Homebrew, if it is on this Mac (for Install with Homebrew).
pub fn brew() -> Option<std::path::PathBuf> {
    ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
        .into_iter()
        .map(std::path::PathBuf::from)
        .chain(std::env::var_os("PATH").into_iter().flat_map(|path| std::env::split_paths(&path).map(|dir| dir.join("brew")).collect::<Vec<_>>()))
        .find(|path| crate::platform::is_executable(path))
}

/// A pull request or an issue, as New worktree's GitHub tab names one: `#1234`, `1234`, or its
/// github.com URL (`…/pull/1234`, `…/issues/1234`). `pull` is None when only the number is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ref {
    pub number: u32,
    pub pull: Option<bool>,
}

/// The pull request or issue `text` names, if it names one.
pub fn parse_ref(text: &str) -> Option<Ref> {
    let text = text.trim();
    let digits = |part: &str| part.parse::<u32>().ok().filter(|number| *number > 0);
    if let Some(number) = text.strip_prefix('#').and_then(digits).or_else(|| digits(text)) {
        return Some(Ref { number, pull: None });
    }
    let rest = text.strip_prefix("https://github.com/").or_else(|| text.strip_prefix("http://github.com/"))?;
    let parts: Vec<&str> = rest.split(['/', '#', '?']).collect();
    let pull = match parts.get(2) {
        Some(&"pull") => true,
        Some(&"issues") => false,
        _ => return None,
    };
    Some(Ref { number: digits(parts.get(3)?)?, pull: Some(pull) })
}

/// A pull request or issue, read with gh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub pull: bool,
    pub number: u32,
    pub title: String,
    pub url: String,
    /// A pull request's branch.
    pub head: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Viewed {
    number: u32,
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    head_ref_name: Option<String>,
}

/// Reads `gh pr view` / `gh issue view --json` output.
pub fn parse_item(json: &str, pull: bool) -> Result<Item, String> {
    let viewed: Viewed = serde_json::from_str(json).map_err(|error| format!("GitHub's answer didn't read: {error}"))?;
    Ok(Item { pull, number: viewed.number, title: viewed.title, url: viewed.url, head: viewed.head_ref_name.filter(|head| !head.is_empty()) })
}

/// The pull request (else the issue) `reference` names, in the repository at `repo`.
pub fn lookup(repo: &std::path::Path, reference: Ref) -> Result<Item, String> {
    let number = reference.number.to_string();
    let view = |kind: &str, fields: &str| -> Result<String, String> {
        let gh = crate::pr::gh().ok_or("GitHub's command line (gh) isn't installed.")?;
        let output = crate::platform::command(gh)
            .current_dir(repo)
            .args([kind, "view", number.as_str(), "--json", fields])
            .output()
            .map_err(|error| format!("Couldn't run gh: {error}"))?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).to_string())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    };
    if reference.pull != Some(false)
        && let Ok(json) = view("pr", "number,title,url,headRefName")
    {
        return parse_item(&json, true);
    }
    if reference.pull == Some(true) {
        return Err(format!("No pull request #{} here.", reference.number));
    }
    let json = view("issue", "number,title,url").map_err(|_| format!("No pull request or issue #{} here.", reference.number))?;
    parse_item(&json, false)
}

/// Who `gh` is signed in as.
pub fn signed_in() -> Result<String, String> {
    let login = gh(&["api", "user", "--jq", ".login"])?;
    if login.is_empty() { Err("Sign in to GitHub with `gh auth login`.".into()) } else { Ok(login) }
}

/// The accounts to list from: `login`, then its organizations.
pub fn owners(login: &str) -> Vec<String> {
    let orgs = gh(&["api", "user/orgs", "--jq", ".[].login"]).unwrap_or_default();
    std::iter::once(login.to_string()).chain(orgs.lines().map(str::trim).filter(|org| !org.is_empty()).map(str::to_string)).collect()
}

/// `owner`'s repositories, newest change first.
pub fn repos(owner: &str) -> Result<Vec<Repo>, String> {
    parse_repos(&gh(&["repo", "list", owner, "--limit", "200", "--json", REPO_FIELDS])?)
}

/// The `gh` arguments that make `name` a private repository under the signed-in account, with
/// `repo` (a repository Loomfox made) as its source and `origin` as its remote. Nothing is pushed.
pub fn create_private_args(name: &str, repo: &std::path::Path) -> Vec<String> {
    vec![
        "repo".into(),
        "create".into(),
        name.into(),
        "--private".into(),
        format!("--source={}", repo.display()),
        "--remote=origin".into(),
    ]
}

/// Makes the private repository of [`create_private_args`]; returns gh's line (its URL).
pub fn create_private(name: &str, repo: &std::path::Path) -> Result<String, String> {
    if name.is_empty() || name.starts_with('-') {
        return Err("Name the repository.".into());
    }
    let args = create_private_args(name, repo);
    gh(&args.iter().map(String::as_str).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_repo_on_github_is_private_and_not_pushed() {
        let args = create_private_args("booking-widget", std::path::Path::new("/c/projects/booking-widget/repo"));
        assert_eq!(args, ["repo", "create", "booking-widget", "--private", "--source=/c/projects/booking-widget/repo", "--remote=origin"]);
        assert!(!args.iter().any(|arg| arg == "--push" || arg == "--public"));
        assert!(create_private("--public", std::path::Path::new("/x")).is_err());
    }

    const LISTED: &str = r#"[
      {"nameWithOwner":"kitsune-studio/book-cover-gen","description":"Cover art experiments","primaryLanguage":{"name":"Python"},"updatedAt":"2026-11-28T10:00:00Z","isPrivate":false,"url":"https://github.com/kitsune-studio/book-cover-gen","defaultBranchRef":{"name":"main"}},
      {"nameWithOwner":"kitsune-studio/booking-widget","description":"Embeddable booking widget","primaryLanguage":{"name":"TypeScript"},"updatedAt":"2026-12-12T08:00:00Z","isPrivate":true,"url":"https://github.com/kitsune-studio/booking-widget","defaultBranchRef":{"name":"main"}},
      {"nameWithOwner":"kitsune-studio/ebook","description":null,"primaryLanguage":null,"updatedAt":"2026-12-01T08:00:00Z","isPrivate":true,"url":"","defaultBranchRef":null}
    ]"#;

    #[test]
    fn gh_lists_read_newest_first_with_blanks_filled() {
        let repos = parse_repos(LISTED).unwrap();
        assert_eq!(repos.iter().map(Repo::name).collect::<Vec<_>>(), ["booking-widget", "ebook", "book-cover-gen"]);
        assert_eq!(repos[0].owner_prefix(), "kitsune-studio/");
        assert_eq!(repos[0].language.as_deref(), Some("TypeScript"));
        assert!(repos[0].private);
        assert_eq!(repos[1].description, "");
        assert_eq!(repos[1].language, None);
        assert_eq!(repos[1].url, "https://github.com/kitsune-studio/ebook", "no URL: GitHub's own");
        assert_eq!(repos[1].default_branch, None);
        assert!(parse_repos("not json").is_err());
    }

    fn repo(full_name: &str) -> Repo {
        Repo {
            full_name: full_name.into(),
            description: String::new(),
            language: None,
            updated: String::new(),
            private: false,
            url: String::new(),
            default_branch: None,
        }
    }

    #[test]
    fn org_slash_repo_searches_every_org_the_typed_one_first() {
        let repos = [repo("kitsune-studio/booking"), repo("den-clinic/booking-api"), repo("kit-god/booking-notes"), repo("den-clinic/site"), repo("kitsune-studio/docs")];
        let names = |found: &[&Repo]| found.iter().map(|repo| repo.full_name.clone()).collect::<Vec<_>>();
        let found = search(&repos, "kitsune-studio", "den-clinic/bo");
        assert_eq!(names(&found.first), ["den-clinic/booking-api"]);
        assert_eq!(names(&found.elsewhere), ["kitsune-studio/booking", "kit-god/booking-notes"]);
        let word = search(&repos, "kitsune-studio", "book");
        assert_eq!(names(&word.first), ["kitsune-studio/booking"], "a plain word stays in the picked org");
        assert!(word.elsewhere.is_empty());
        let any_org = search(&repos, "kitsune-studio", "/site");
        assert_eq!(names(&any_org.elsewhere), ["den-clinic/site"], "no org typed: everything is elsewhere");
    }

    #[test]
    fn the_linked_org_is_where_most_projects_come_from() {
        let origins = ["den-clinic/a", "kitsune-studio/b", "Kitsune-Studio/c"].map(String::from);
        assert_eq!(linked_org(&origins).as_deref(), Some("kitsune-studio"));
        assert_eq!(linked_org(&[]), None);
    }

    #[test]
    fn a_pull_request_or_issue_is_named_by_number_or_url() {
        assert_eq!(parse_ref("#1234"), Some(Ref { number: 1234, pull: None }));
        assert_eq!(parse_ref(" 42 "), Some(Ref { number: 42, pull: None }));
        assert_eq!(parse_ref("https://github.com/kitsune-studio/booking/pull/7"), Some(Ref { number: 7, pull: Some(true) }));
        assert_eq!(parse_ref("https://github.com/kitsune-studio/booking/issues/9#issuecomment-1"), Some(Ref { number: 9, pull: Some(false) }));
        assert_eq!(parse_ref("booking-form"), None);
        assert_eq!(parse_ref("#0"), None);
        assert_eq!(parse_ref("https://gitlab.com/a/b/-/issues/3"), None);
        let item = parse_item(r#"{"number":7,"title":"Paginate slots","url":"https://github.com/o/r/pull/7","headRefName":"bram/slots"}"#, true).unwrap();
        assert_eq!((item.title.as_str(), item.head.as_deref()), ("Paginate slots", Some("bram/slots")));
    }

    #[test]
    fn the_device_code_and_page_come_from_gh_output() {
        let said = "! First copy your one-time code: 1A2B-3C4D\nPress Enter to open https://github.com/login/device in your browser...\n";
        assert_eq!(device_code(said), Some(("1A2B-3C4D".into(), "https://github.com/login/device".into())));
        let no_page = "! First copy your one-time code: 9Z9Z-0000\n";
        assert_eq!(device_code(no_page).map(|(_, url)| url).as_deref(), Some(DEVICE_URL));
        assert_eq!(device_code("Waiting for authentication...\n"), None);
    }

    #[test]
    fn the_state_follows_gh_its_sign_in_and_the_globes_consent() {
        assert_eq!(access(false, None, true), Access::Missing);
        assert_eq!(access(true, None, true), Access::SignedOut);
        assert_eq!(access(true, Some("kit-god".into()), false), Access::Found("kit-god".into()));
        assert_eq!(access(true, Some("kit-god".into()), true), Access::Ready("kit-god".into()));
        let new = "github.com\n  ✓ Logged in to github.com account kit-god (keyring)\n  - Active account: true\n";
        let old = "github.com\n  ✓ Logged in to github.com as kit-god (oauth_token)\n";
        assert_eq!(status_login(new).as_deref(), Some("kit-god"));
        assert_eq!(status_login(old).as_deref(), Some("kit-god"));
        assert_eq!(status_login("You are not logged into any GitHub hosts. To log in, run: gh auth login"), None);
    }

    #[test]
    fn consent_is_kept_in_globe_toml() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("globe.toml"), "account = \"you\"\n").unwrap();
        assert!(!consented(dir.path()));
        consent(dir.path()).unwrap();
        assert!(consented(dir.path()));
        let text = std::fs::read_to_string(dir.path().join("globe.toml")).unwrap();
        assert!(text.contains("account = \"you\"") && text.contains("github = \"gh\""));
    }

    #[test]
    fn a_private_url_says_to_connect() {
        let url = "https://github.com/kitsune-studio/secret";
        let said = "remote: Repository not found. fatal: repository 'https://github.com/kitsune-studio/secret/' not found";
        assert_eq!(clone_error(url, said), "This repo is private. Connect GitHub to clone it.");
        let prompt = "fatal: could not read Username for 'https://github.com': terminal prompts disabled";
        assert_eq!(clone_error(url, prompt), "This repo is private. Connect GitHub to clone it.");
        assert_eq!(clone_error("https://example.com/x.git", said), said, "not GitHub: git's words");
        assert_eq!(clone_error(url, "fatal: unable to access: Could not resolve host"), "fatal: unable to access: Could not resolve host");
    }

    #[test]
    fn a_query_matches_names_and_puts_those_starting_with_it_first() {
        let repos = parse_repos(LISTED).unwrap();
        let names = |query: &str| matching(&repos, query).into_iter().map(Repo::name).collect::<Vec<_>>();
        assert_eq!(names("book"), ["booking-widget", "book-cover-gen", "ebook"]);
        assert_eq!(names("BOOKING"), ["booking-widget"]);
        assert_eq!(names(" ").len(), 3);
        assert!(names("calendar").is_empty());
    }
}
