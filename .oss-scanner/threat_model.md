# Threat model

## What this project does and where untrusted input enters

Loomfox is a desktop app and a command line tool (`loomfox`) that start coding agents (Claude Code,
Codex, Gemini CLI and others) in terminals on the user's own machine, hand them tasks, and keep the
company's data as plain TOML and Markdown files under `~/loomfox`. The agents run with the user's
privileges by design; Loomfox's job is to start them only where and how the user allowed, and to keep
anything the agents or a repository write from widening that.

Untrusted input enters from:

- **Repositories the user clones or opens.** Their files, git config, hooks, submodules, remotes and
  branch names. A cloned repository must never run code or change Loomfox's or git's behaviour
  without the user trusting it.
- **Agent output.** Everything an agent prints into its terminal, and every file it writes in its
  worktree or in the company folder (task reports, `MEMORY.md`, skills, mail, `done` reports).
  Treat agents as able to write anything they like into those places.
- **The session host socket.** `loomfox-host` listens on a local socket that the app and the CLI use
  to start, read and type into sessions. Other local users must not reach it.
- **Downloaded indexes and skills.** The connector and bot-template indexes, skills added from git
  repositories, and preset skills. Only entries pinned by hash in the bundled verified lists are
  trusted.
- **Text pasted or typed into an agent's terminal by Loomfox** (answers to an agent's question,
  prompts). It must stay text and never become terminal key sequences.
- **Files Loomfox exports** (CSV spending reports) that the user opens in a spreadsheet.

## Components that matter most / least

Most important:

- `crates/loomfox-core`: the folder model, git and worktree handling (`git.rs`, `worktree_setup.rs`,
  `pr.rs`, `task.rs`), folder trust for agents (`folder_trust.rs`), hiring and approvals
  (`hire.rs`, `approval.rs`), dispatch and orchestration (`dispatch.rs`, `orchestrate.rs`, `mail.rs`),
  skills (`skills.rs`, `skill_library.rs`, `bots.rs`), connectors and finance.
- `crates/loomfox-host`: the session host, its socket and its protocol.
- `crates/loomfox-agents` and `crates/loomfox-term`: starting agent CLIs in PTYs and parsing their
  output.
- `crates/loomfox-cli`: the `loomfox` command, which agents themselves call.

Less important but in scope: `app/` (the GPUI desktop app; not built in this image, read its source).
Out of scope: `bench/`, `scripts/`, `docs/`, and third-party code pulled in by Cargo (GPUI and its
Zed dependencies).

## How to exercise it

- `cargo test --workspace --exclude loomfox-app` runs the unit tests and the CLI integration tests in
  `crates/loomfox-cli/tests/`. Tests build a throwaway Loomfox folder and point `LOOMFOX_ROOT` and
  `LOOMFOX_STATE_DIR` at it.
- `target/debug/loomfox` with `LOOMFOX_ROOT=/tmp/lf` set works on a scratch folder: create a company
  folder (`globes/<name>/companies/<company>/company.toml`), then `loomfox project create`, `loomfox
  task ...`, `loomfox agent launch`. Set `LOOMFOX_AGENT_PATH` to a folder holding a stub `claude`
  script so no real agent runs.

## How you rate severity

- **Critical:** content from a cloned repository, an index, a downloaded skill or a remote runs code
  or reads the user's credentials without the user's consent; or another local user gains control of
  the session host.
- **High:** an agent (or text it writes) grants itself something only the user may grant: trusting a
  folder, approving its own approval request (merge, spend, hire), raising its budget, turning on a
  connector, or typing into another session; Loomfox writing to the agents' own settings
  (`~/.claude`, `~/.codex`) without asking; a push or fetch that uses a repository's credential helper
  or sends the user's credentials to a host the user did not choose; a path traversal or symlink that
  makes Loomfox write outside the company folder or a task's worktree.
- **Medium:** terminal escape sequences that hide or forge what the user sees in a session or the
  app; CSV or Markdown injection in exported or rendered files; leaking one company's data into
  another's.
- **Low:** denial of service, crashes on malformed files Loomfox itself wrote, missing hardening with
  no shown impact.

An agent doing harmful things inside the permissions the user gave it (its own worktree, its own
tools) is not a Loomfox vulnerability. Findings need a path from untrusted input to the effect.

## Anything to leave alone

- Saved browser sign-ins and connector keys live in the macOS Keychain; that code does not run on
  Linux, so judge it from source only.
- Do not report that agents run with the user's privileges, or that the user can approve requests
  themselves: both are intended.
