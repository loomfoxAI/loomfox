# AGENTS.md

Instructions for AI coding agents working in this repository. People should read
[CONTRIBUTING.md](CONTRIBUTING.md); this file says the same things, plus what an agent needs to
know before it changes code.

## What this is

Loomfox is a Rust desktop app (GPUI) and a command-line tool, `loomfox`, for running teams of AI
coding agents. It is one Cargo workspace:

- `app/`: the GPUI window (package `loomfox-app`). The UI is in `app/src/shell/`, by atomic
  design: `templates/`, `pages/`, `organisms/`, `molecules/`, `atoms/`.
- `crates/loomfox-core`: the `~/loomfox` folder as data. No UI.
- `crates/loomfox-agents`: the agent catalog, session records and `loomfox hook`.
- `crates/loomfox-term`: terminals (PTY and screen state).
- `crates/loomfox-host`: the session host that keeps agents running.
- `crates/loomfox-cli`: the `loomfox` command (package `loomfox`).
- `skills/`: the agent skills the app installs.

`mobile/ios` and `mobile/android` are the phone apps: separate workspaces with their own lockfiles,
so the commands below don't cover them (see [mobile/README.md](mobile/README.md)).

The app and the command share everything below them. Put data logic in `loomfox-core` and session
logic in `loomfox-host`, not in the app or the CLI. [docs/DEVELOPING.md](docs/DEVELOPING.md) has
the full layout, the file formats and the known gaps. Read the part about the area you change.

## Commands

```sh
cargo clippy --workspace --all-targets -- -D warnings   # must pass with 0 warnings
cargo test --workspace                                   # must pass
cargo test -p loomfox-core                               # one crate, while you work
cargo run -p loomfox -- status                           # the command
```

The toolchain is pinned in `rust-toolchain.toml`. CI runs clippy and the tests on macOS for each
pull request (`.github/workflows/ci.yml`).

To check a UI change without a real window, render it offscreen and look at the PNG:

```sh
LOOMFOX_ROOT=/tmp/lf-check LOOMFOX_SCREENSHOT=/tmp/loomfox.png cargo run -p loomfox-app --features screenshot
```

The `LOOMFOX_SCREENSHOT_*` variables in DEVELOPING.md open menus, click and select rows first.

## Rules

### Don't touch real data or real agents

- Set `LOOMFOX_ROOT` to a scratch folder for every run of the app, the command or a test. Never
  read or write the real `~/loomfox`.
- Never start a real Claude Code, Codex or other agent session from a test or a check. Tests use
  stub agents. Point `LOOMFOX_AGENT_PATH` at a folder of stubs.
- Never write to an agent's own settings (`~/.claude`, `~/.codex` and the like). The one exception
  is a folder-trust key in `~/.claude.json`, written only by `folder_trust` (see below). Tests
  point `HOME` at a scratch folder and never touch the real file.

### Keep the product's promises

- Loomfox never answers an agent's permission or trust prompt for the user, and never types
  into a session that shows one. Don't add code that does, even in a convenience path. Folder
  trust comes only from the user's explicit grant in Loomfox (at hire, or Allow on the thread's
  note), recorded as `trust_folders` in the bot's `fox.toml`, and is applied before launch: one
  `projects["<channel folder>"].hasTrustDialogAccepted` key in `~/.claude.json` (every other byte
  kept, written atomically), or Codex's per-launch `-c projects=…`. No grant, no key.
- Workers start clean (without the user's plugins and hooks) but keep the user's permission rules.
  Don't widen what an agent may do.
- Security problems go to [SECURITY.md](SECURITY.md), not to a public issue or pull request.

### Code

- **Don't run `cargo fmt` on the workspace.** There is no rustfmt config, and a full format
  rewrites code you didn't touch. Format only the lines you changed.
- Keep platform-specific code together behind one small interface per area (a `platform` module),
  not in `#[cfg]`s scattered through other code. macOS works today; Windows and Linux are in
  progress, so don't assume macOS-only paths, tools or keys in shared code.
- `app/src/ui/` holds the hyuskui components. Build new Loomfox pieces in `app/src/shell/`
  instead of changing them.
- `crates/loomfox-core/skills/` is a copy of `skills/` for crates.io, and a test checks that they
  match. After you edit `skills/`, copy it over the crate's copy.
- Add a test that fails without your change. Keep a pull request to one change.
- If you port code from another project, credit it in
  [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and keep its license.
- When behavior changes, update DEVELOPING.md in the same pull request, including "Stubbed and
  known gaps".

### Spacing (Companies pages)

The constants live in `app/src/shell/templates/companies.rs`. Use them, not new numbers.

| Constant | Value | What it sets |
|---|---|---|
| `PAGE_X` | 32 | Left and right inset of every page: its header bar and its body |
| `PAGE_TOP` | 24 | Space above a page body that has no header bar |
| `PAGE_BOTTOM` | 32 | Space under the last card on a page |
| `CARD_GAP` | 16 | Space between cards and between a page's groups |
| `PANEL_PAD` | 20 | Padding inside a side panel (run panel, org chart's bot panel) |
| `PAGE_BAR_H` | 64 | Height of a page's header bar |

- Draw a page's content in `page_body` (or `page_scroll`, which wraps it), and its header in
  `page_bar`. Then the header and the body share one inset.
- Every `Page` says how it meets the inset in `Page::frame()`, which has no catch-all, so a new
  page has to choose. `Body` pages are checked by the `page_inset` test. `Rows` pages (full-width
  boards and lists) pad each row by `PAGE_X`. `Panes` pages (chats, the task page) pad each pane.
- Text and cards never touch the edge of the area or panel they sit in.

### Words

- In UI text and docs, an AI agent is a **worker**. Code and file names often say `fox` for the
  same thing; keep that in identifiers, but show "worker" to people.
- Write UI text and docs in short, plain sentences. Say what something does, not how impressive
  it is.

### Privacy

Don't commit anything personal: home-folder paths of real people, real names, emails, keys,
tokens or screenshots of someone's machine. Test fixtures use made-up people and paths
(`/Users/ren`, `/home/me`).

## Pull requests

Fill in every section of
[.github/pull_request_template.md](.github/pull_request_template.md), including which AI model
wrote or helped with the change. Name the branch after the change (`fix/terminal-wheel`), not
after a task id from your own tools, and don't link to issues or task trackers only you can open.
