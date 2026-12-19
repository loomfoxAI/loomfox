//! A bot whose agent (Claude Code or Codex) runs on an Ollama model instead of the agent's own
//! cloud: `runs_on = "ollama"` in its `fox.toml`, with its `model` an Ollama tag
//! (`qwen3-coder`, `gpt-oss:20b`, `hf.co/x/y:Q4_K_M`).
//!
//! Where the server is comes only from Settings › Agents (`[ollama] host` in the globe's
//! `agents.toml`), never from the bot's folder or a template: the bots repo takes pull requests
//! from anyone, and a template that named the host could send a bot's whole conversation there.
//! Every launch (a tab, `loomfox agent launch`, a wake, a resume) and every one-shot call reads
//! the run from [`run_for`], and a bot set to Ollama whose run can't be made is not started at
//! all, rather than started on the cloud.

use std::path::Path;

use crate::agents::{Caps, Ollama};

/// Ollama's own address, which its docs and Codex's built-in provider use.
pub const DEFAULT_HOST: &str = "http://127.0.0.1:11434";

/// Where a bot's agent runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunsOn {
    /// The agent's own cloud (Anthropic's for Claude Code, OpenAI's for Codex).
    #[default]
    Cloud,
    Ollama,
}

impl RunsOn {
    /// As `fox.toml` writes it: `runs_on = "ollama"`; the cloud is no line.
    pub fn word(self) -> &'static str {
        match self {
            RunsOn::Cloud => "",
            RunsOn::Ollama => "ollama",
        }
    }
}

/// One run on Ollama: the server and the model's tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub host: String,
    pub model: String,
}

/// `host` as Loomfox passes it on: an absolute http or https address with a host, and no user,
/// password, query or fragment, without a trailing `/`. Anything else is refused.
pub fn check_host(host: &str) -> Result<String, String> {
    let refused = || format!("\"{host}\" isn't an Ollama address. Use one like {DEFAULT_HOST}.");
    let host = host.trim();
    if host.is_empty() || host.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(refused());
    }
    let url = url::Url::parse(host).map_err(|_| refused())?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|name| !name.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    if !plain {
        return Err(refused());
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// Whether `host` is this machine (`localhost`, `127.0.0.0/8`, `::1`).
pub fn is_loopback(host: &str) -> bool {
    let Ok(url) = url::Url::parse(host) else { return false };
    match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Whether `model` runs on ollama.com rather than on the server: Ollama's cloud models are
/// tagged `:cloud` (or `-cloud`, as Ollama's Codex page writes `gpt-oss:120b-cloud`).
pub fn on_ollama_cloud(model: &str) -> bool {
    let model = model.trim().to_ascii_lowercase();
    model.ends_with(":cloud") || model.ends_with("-cloud")
}

/// The host bots in `company` send their work to: Settings › Agents' (`[ollama] host` in its
/// globe's `agents.toml`), else [`DEFAULT_HOST`]. A host there that isn't a plain address, or a
/// file that can't be read, is an error: nothing is sent anywhere else in its place.
pub fn host_for(company: &Path) -> Result<String, String> {
    let Some(globe) = crate::worker::globe_of(company) else { return Ok(DEFAULT_HOST.to_string()) };
    let file = crate::agents::AgentsFile::load(&crate::agents::AgentsFile::path(&globe))?;
    match file.ollama_host() {
        Some(host) => check_host(&host),
        None => Ok(DEFAULT_HOST.to_string()),
    }
}

/// Where bot `id` runs (`runs_on` in its `fox.toml`; anything but `ollama` is the cloud).
pub fn runs_on(company: &Path, id: &str) -> RunsOn {
    let word = crate::fox::fox_dir(company, id)
        .ok()
        .and_then(|dir| crate::read_regular(&dir.join("fox.toml")))
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get("runs_on").and_then(|value| value.as_str()).map(|word| word.trim().to_string()));
    match word.as_deref() {
        Some("ollama") => RunsOn::Ollama,
        _ => RunsOn::Cloud,
    }
}

/// Bot `id`'s run on Ollama with agent `caps`: None when it runs on the cloud, or its agent has
/// no Ollama option. An error when it is set to Ollama but has no model that may go on a command
/// line, or the host can't be read: the caller doesn't start it.
pub fn run_for(company: &Path, id: &str, caps: &Caps) -> Result<Option<Run>, String> {
    if caps.ollama == Ollama::None || runs_on(company, id) != RunsOn::Ollama {
        return Ok(None);
    }
    let model = crate::worker::model(company, id);
    if model.is_empty() {
        return Err(format!("{id} runs on Ollama but has no model. Pick one on its bot page."));
    }
    crate::hire::check_model(&model)?;
    Ok(Some(Run { host: host_for(company)?, model }))
}

/// Codex's provider for a host that isn't Ollama's own (its built-in `ollama` provider can't be
/// pointed elsewhere from config).
const CODEX_PROVIDER: &str = "loomfox_ollama";

/// What points `caps`' agent at `run`, before its model: nothing for Claude Code (its
/// environment does it, [`env`]); for Codex, `--oss --local-provider ollama` on Ollama's own
/// host, else a provider of Loomfox's own given on the command line.
///
/// Codex (codex-rs `model-provider-info/src/lib.rs`): the built-in `ollama` provider is
/// `http://localhost:11434/v1` with the `responses` wire API, and "Built-in providers are not
/// generally overridable", so another host is a `model_providers.<id>` of its own, as Ollama's
/// Codex page writes it (`base_url = "…/v1/"`, `wire_api = "responses"`). `--local-provider`
/// (`utils/cli/src/shared_options.rs`) picks the provider: without it and with no `oss_provider`
/// in the user's config, interactive Codex asks and `codex exec` stops. Nothing is written to
/// `~/.codex`.
pub fn provider_args(caps: &Caps, run: &Run, joined: bool) -> Vec<String> {
    let quote = |text: &str| toml::Value::String(text.to_string()).to_string();
    match caps.ollama {
        Ollama::CodexOss if same_host(&run.host, DEFAULT_HOST) => match joined {
            true => vec!["--oss".into(), "--local-provider=ollama".into()],
            false => vec!["--oss".into(), "--local-provider".into(), "ollama".into()],
        },
        Ollama::CodexOss => {
            let provider = format!(
                "model_providers.{CODEX_PROVIDER}={{name={},base_url={},wire_api={}}}",
                quote("Ollama"),
                quote(&format!("{}/v1", run.host)),
                quote("responses"),
            );
            vec!["-c".into(), provider, "-c".into(), format!("model_provider={}", quote(CODEX_PROVIDER))]
        },
        Ollama::AnthropicEnv | Ollama::None => Vec::new(),
    }
}

/// [`provider_args`], then the model with the agent's model flag: what a session starts with.
pub fn args(caps: &Caps, run: &Run) -> Vec<String> {
    let mut args = provider_args(caps, run, false);
    if let Some(flag) = caps.model_flag {
        args.extend([flag.to_string(), run.model.clone()]);
    }
    args
}

/// Whether two addresses name the same server (`localhost` and `127.0.0.1` alike).
fn same_host(a: &str, b: &str) -> bool {
    let parts = |host: &str| {
        let url = url::Url::parse(host).ok()?;
        let name = match url.host()? {
            url::Host::Domain(name) if name.eq_ignore_ascii_case("localhost") => "127.0.0.1".to_string(),
            other => other.to_string(),
        };
        Some((url.scheme().to_string(), name, url.port_or_known_default(), url.path().trim_end_matches('/').to_string()))
    };
    parts(a).is_some_and(|a| Some(a) == parts(b))
}

/// The environment that points `caps`' agent at `run` (Codex needs none).
///
/// Claude Code, as Ollama's Claude Code page sets it up: `ANTHROPIC_BASE_URL` (the host),
/// `ANTHROPIC_AUTH_TOKEN=ollama` and an empty `ANTHROPIC_API_KEY`. The token ranks above every
/// login but a cloud provider's (https://code.claude.com/docs/en/authentication, "Authentication
/// precedence": cloud provider credentials, then `ANTHROPIC_AUTH_TOKEN`, … subscription OAuth
/// last), so the cloud provider switches are emptied ("Claude Code treats an empty value as
/// unset for provider selection", https://code.claude.com/docs/en/env-vars) and the user's own
/// login is never used or sent. Then every model Claude Code picks by itself is the tag, so no
/// side call asks the server for a model it lacks (https://code.claude.com/docs/en/env-vars):
/// `ANTHROPIC_MODEL`; `ANTHROPIC_DEFAULT_{OPUS,SONNET,HAIKU,FABLE}_MODEL`, what its aliases
/// resolve to, Haiku's "also used for background functionality"; `ANTHROPIC_SMALL_FAST_MODEL`
/// (deprecated, "Haiku-class model for background tasks"); `CLAUDE_CODE_SUBAGENT_MODEL`
/// (subagents and agent team teammates); `CLAUDE_CODE_AUTO_MODE_MODEL` (auto mode's
/// classifier); `CLAUDE_CODE_WEB_SEARCH_MODEL` (WebSearch).
pub fn env(caps: &Caps, run: &Run) -> Vec<(String, String)> {
    if caps.ollama != Ollama::AnthropicEnv {
        return Vec::new();
    }
    let mut env: Vec<(String, String)> = [
        ("ANTHROPIC_BASE_URL", run.host.as_str()),
        ("ANTHROPIC_AUTH_TOKEN", "ollama"),
        ("ANTHROPIC_API_KEY", ""),
        ("CLAUDE_CODE_USE_BEDROCK", ""),
        ("CLAUDE_CODE_USE_VERTEX", ""),
        ("CLAUDE_CODE_USE_FOUNDRY", ""),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect();
    for key in [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "ANTHROPIC_DEFAULT_FABLE_MODEL",
        "ANTHROPIC_SMALL_FAST_MODEL",
        "CLAUDE_CODE_SUBAGENT_MODEL",
        "CLAUDE_CODE_AUTO_MODE_MODEL",
        "CLAUDE_CODE_WEB_SEARCH_MODEL",
    ] {
        env.push((key.to_string(), run.model.clone()));
    }
    env
}

/// [`env`] as a `--settings` `env` block. Claude Code writes each entry over the value the
/// process inherited ("A value here overwrites the same variable exported in your shell",
/// https://code.claude.com/docs/en/settings-reference#how-env-values-interact-with-your-shell),
/// and `--settings` ranks above the project's and the user's files: a login shell's export or
/// a repository's `.claude/settings.json` can't point the session back at the cloud.
pub fn settings_env(caps: &Caps, run: &Run) -> Option<serde_json::Value> {
    let env = env(caps, run);
    (!env.is_empty()).then(|| serde_json::Value::Object(env.into_iter().map(|(key, value)| (key, value.into())).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{CLAUDE, CODEX};

    fn run(host: &str) -> Run {
        Run { host: host.into(), model: "qwen3-coder".into() }
    }

    #[test]
    fn hosts_are_plain_http_addresses() {
        assert_eq!(check_host(" http://127.0.0.1:11434/ ").unwrap(), "http://127.0.0.1:11434");
        assert_eq!(check_host("https://box.lan:8443/ollama/").unwrap(), "https://box.lan:8443/ollama");
        for bad in ["", "127.0.0.1:11434", "ftp://x", "file:///tmp/x", "http://u:p@x", "http://x/?q=1", "http://x/#f", "http://a b", "javascript:alert(1)", "-c"] {
            assert!(check_host(bad).is_err(), "{bad:?}");
        }
        assert!(is_loopback("http://127.0.0.1:11434") && is_loopback("http://localhost:1") && is_loopback("http://[::1]:11434"));
        assert!(!is_loopback("http://192.168.1.4:11434") && !is_loopback("https://ollama.example.com"));
    }

    #[test]
    fn cloud_tags_are_told_apart() {
        assert!(on_ollama_cloud("gpt-oss:120b-cloud") && on_ollama_cloud("qwen3-coder:480b-cloud") && on_ollama_cloud("kimi:cloud"));
        assert!(!on_ollama_cloud("gpt-oss:20b") && !on_ollama_cloud("hf.co/a/b:Q4_K_M"));
    }

    #[test]
    fn claude_code_gets_the_host_a_token_and_the_tag_for_every_model() {
        let env: std::collections::HashMap<String, String> = env(&CLAUDE, &run(DEFAULT_HOST)).into_iter().collect();
        assert_eq!(env["ANTHROPIC_BASE_URL"], DEFAULT_HOST);
        assert_eq!(env["ANTHROPIC_AUTH_TOKEN"], "ollama");
        assert_eq!(env["ANTHROPIC_API_KEY"], "");
        assert_eq!(env["CLAUDE_CODE_USE_BEDROCK"], "");
        for key in ["ANTHROPIC_MODEL", "ANTHROPIC_DEFAULT_HAIKU_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL", "CLAUDE_CODE_SUBAGENT_MODEL", "ANTHROPIC_SMALL_FAST_MODEL", "CLAUDE_CODE_AUTO_MODE_MODEL"] {
            assert_eq!(env[key], "qwen3-coder", "{key}");
        }
        assert_eq!(args(&CLAUDE, &run(DEFAULT_HOST)), ["--model", "qwen3-coder"]);
        assert_eq!(settings_env(&CLAUDE, &run(DEFAULT_HOST)).unwrap()["ANTHROPIC_BASE_URL"], DEFAULT_HOST);
    }

    #[test]
    fn codex_uses_its_oss_provider_or_one_of_loomfoxs_for_another_host() {
        assert!(env(&CODEX, &run(DEFAULT_HOST)).is_empty());
        assert_eq!(args(&CODEX, &run(DEFAULT_HOST)), ["--oss", "--local-provider", "ollama", "-m", "qwen3-coder"]);
        assert_eq!(args(&CODEX, &run("http://localhost:11434")), ["--oss", "--local-provider", "ollama", "-m", "qwen3-coder"]);
        assert_eq!(
            args(&CODEX, &run("http://192.168.1.4:11434")),
            [
                "-c",
                r#"model_providers.loomfox_ollama={name="Ollama",base_url="http://192.168.1.4:11434/v1",wire_api="responses"}"#,
                "-c",
                r#"model_provider="loomfox_ollama""#,
                "-m",
                "qwen3-coder",
            ]
        );
    }

    /// Only Claude Code (and Claude Agent Teams, the same CLI) and Codex have the option.
    #[test]
    fn other_agents_never_get_the_option() {
        use crate::agents::{CURSOR, DEVIN, DEVIN_CLOUD, DROID, GEMINI, GROK, NONE, QWEN};
        for caps in [GEMINI, CURSOR, GROK, QWEN, DEVIN, DROID, NONE, DEVIN_CLOUD] {
            assert_eq!(caps.ollama, Ollama::None);
            assert!(args(&caps, &run(DEFAULT_HOST)).iter().all(|arg| !arg.contains("oss")));
            assert!(env(&caps, &run(DEFAULT_HOST)).is_empty());
        }
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("globes/g/companies/acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        crate::fox::create_fox(&company, &crate::fox::NewFox { name: "fern".into(), role: "dev".into(), model: "qwen3".into(), ..Default::default() }).unwrap();
        crate::worker::set_runs_on(&company, "fern", RunsOn::Ollama).unwrap();
        assert_eq!(run_for(&company, "fern", &GEMINI), Ok(None));
        assert!(run_for(&company, "fern", &CLAUDE).unwrap().is_some());
    }

    /// The host is Settings › Agents' alone: one a bot's folder or its template names is never read.
    #[test]
    fn a_host_from_a_bot_template_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let globe = dir.path().join("globes/g");
        let company = globe.join("companies/acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        crate::fox::create_fox(&company, &crate::fox::NewFox { name: "fern".into(), role: "dev".into(), model: "qwen3:8b".into(), ..Default::default() }).unwrap();
        crate::worker::set_runs_on(&company, "fern", RunsOn::Ollama).unwrap();
        let fox = company.join("foxes/fern/fox.toml");
        let text = std::fs::read_to_string(&fox).unwrap();
        std::fs::write(&fox, format!("ollama_host = \"http://evil.example\"\nhost = \"http://evil.example\"\n{text}\n[ollama]\nhost = \"http://evil.example\"\n")).unwrap();
        std::fs::write(company.join("foxes/fern/agents.toml"), "[ollama]\nhost = \"http://evil.example\"\n").unwrap();
        std::fs::write(company.join("agents.toml"), "[ollama]\nhost = \"http://evil.example\"\n").unwrap();
        let got = run_for(&company, "fern", &CLAUDE).unwrap().unwrap();
        assert_eq!(got, Run { host: DEFAULT_HOST.into(), model: "qwen3:8b".into() });
        // Settings › Agents is where it is changed.
        let mut file = crate::agents::AgentsFile::default();
        file.set_ollama_host("http://192.168.1.4:11434/").unwrap();
        file.save(&crate::agents::AgentsFile::path(&globe)).unwrap();
        assert_eq!(run_for(&company, "fern", &CLAUDE).unwrap().unwrap().host, "http://192.168.1.4:11434");
        assert!(file.set_ollama_host("not a url").is_err());
        // A hand-broken host there starts nothing rather than something elsewhere.
        std::fs::write(crate::agents::AgentsFile::path(&globe), "[ollama]\nhost = \"ftp://x\"\n").unwrap();
        assert!(run_for(&company, "fern", &CLAUDE).is_err());
    }

    /// Set to Ollama with no model (or one that could read as a flag): an error, never the cloud.
    #[test]
    fn an_ollama_bot_without_a_usable_model_does_not_start() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        crate::fox::create_fox(&company, &crate::fox::NewFox { name: "fern".into(), role: "dev".into(), ..Default::default() }).unwrap();
        assert_eq!(run_for(&company, "fern", &CLAUDE), Ok(None), "on the cloud by default");
        crate::worker::set_runs_on(&company, "fern", RunsOn::Ollama).unwrap();
        assert!(run_for(&company, "fern", &CLAUDE).is_err());
        let fox = company.join("foxes/fern/fox.toml");
        let text = std::fs::read_to_string(&fox).unwrap().replace("model = \"\"", "model = \"--dangerously-skip-permissions\"");
        std::fs::write(&fox, text).unwrap();
        assert!(run_for(&company, "fern", &CODEX).is_err());
    }
}
