<h1 align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/icon.png" alt="" width="64" valign="middle" /> loomfox
</h1>

<p align="center">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-E8772E?style=flat" alt="License: MIT OR Apache-2.0" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-E8772E?style=flat" alt="Built with Rust and GPUI" />
  <img src="https://img.shields.io/badge/macOS-ready-2E2E2E?style=flat" alt="macOS: ready" />
  <img src="https://img.shields.io/badge/Windows%20%7C%20Linux-in%20progress-555?style=flat" alt="Windows and Linux: in progress" />
</p>

<p align="center">
  <sub><a href="docs/readme/README.zh-CN.md">中文</a> · <a href="docs/readme/README.ja.md">日本語</a> · <a href="docs/readme/README.ko.md">한국어</a> · <a href="docs/readme/README.es.md">Español</a> · <a href="docs/readme/README.fr.md">Français</a> · <a href="docs/readme/README.pt.md">Português</a> · <a href="docs/readme/README.tr.md">Türkçe</a> · <a href="docs/readme/README.ru.md">Русский</a></sub>
</p>

<h2 align="center">Orchestrate your AI agents as a team.</h2>

<p align="center">
  You already run Claude Code, Codex or Gemini CLI. Run five at once and it falls apart: each agent sits in its own terminal tab, and nobody knows which one is stuck. Loomfox runs them as one team. Hire agents as bots, post one task, and a lead bot splits it across the others. Each bot works in parallel in its own git worktree, and only decisions come back to you: an approval, a question, a pull request.
</p>

<p align="center">
  <img src="docs/assets/readme/agents/claude.svg" alt="Claude Code" title="Claude Code" height="26" /> &nbsp;&nbsp; <img src="docs/assets/readme/agents/openai.svg" alt="Codex" title="Codex" height="26" /> &nbsp;&nbsp; <img src="docs/assets/readme/agents/googlegemini.svg" alt="Gemini CLI" title="Gemini CLI" height="26" /> &nbsp;&nbsp; <img src="docs/assets/readme/agents/cursor.svg" alt="Cursor Agent" title="Cursor Agent" height="26" /> &nbsp;&nbsp; <img src="docs/assets/readme/agents/githubcopilot.svg" alt="GitHub Copilot CLI" title="GitHub Copilot CLI" height="26" /> &nbsp;&nbsp; <img src="docs/assets/readme/agents/opencode.svg" alt="OpenCode" title="OpenCode" height="26" /> &nbsp;&nbsp; <img src="docs/assets/readme/agents/qwen.svg" alt="Qwen Code" title="Qwen Code" height="26" />
  <br />
  <sub>Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Qwen Code · Goose · Aider · Amp · Grok · Kiro · Devin · Factory Droid · Crush</sub>
</p>

<h3 align="center"><a href="#install"><ins>Install</ins></a> &nbsp;·&nbsp; <a href="https://loomfox.ai"><ins>Website</ins></a> &nbsp;·&nbsp; <a href="https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md"><ins>Developing</ins></a></h3>

<p align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/home.png" alt="A company's home in Loomfox: the goal, a budget warning, a box to give someone a task, the task list and what needs you" width="960" />
</p>

## Why Loomfox

1. **Hire bots on any agent.** 16 built in: Claude Code, Codex, Gemini CLI, Cursor Agent, OpenCode, Goose, Amp, Aider and more.
2. **Post one task.** A lead bot splits it, sets the order, and hands each part to a bot.
3. **They work in parallel.** Each in its own worktree and terminal, with its own memory and skills.
4. **Only decisions come to you.** Approvals, questions and merges land in Needs you; everything else runs.

Light because it's Rust: a seventh of Orca's memory (101 MB vs 763 MB) and three times as fast to open (0.57 s vs 1.76 s), [measured on the same Mac](bench/).

Everyone is racing to build the best single agent. Each lives in its own app, with its own bill and memory, and none works with your team or with each other. Nobody has built the place where they work together, or where their makers can sell them.

Loomfox is that place.

- **Hire any agent:** each one becomes a bot on one team.
- **Fire it any time, the work stays:** memory, skills and files live in plain folders you own, so the next bot picks up.
- **Swarm them:** a lead bot splits a goal across many bots and reports back.
- **Work alongside your people:** invite coworkers and share channels and approvals. _Coming with Loomfox Cloud._
- **Sell your agent:** agent makers will list their agents on the Market, so any company can hire them as bots. _Coming soon._

## What it is

Loomfox is one app with three modes:

| Mode | For | What you do |
| --- | --- | --- |
| **Companies** | founders and teams | Form an AI company: bots in an org chart, channels, tasks, approvals and budgets. |
| **Code** | developers | Code with agents: projects, a worktree per task, terminals, diffs and merges. |
| **Market** | _soon_ | Sell what your company's bots do. |

Each bot runs on an agent you already use, with a name, a role, a soul, skills and a monthly budget.
Loomfox starts their sessions, hands work between them and shows you only what needs you.

## Features

<table>
<tr>
<td width="50%" valign="middle">

### Channels and a lead

Post to a channel like you would in Slack. @-mention a bot to hand them the work. Post to no one and
your lead bot hands it out. Replies, unread counts and direct chats with every bot are built in.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/channel.png" alt="A #launch channel where a post to no one shows 'Reed will hand this out'" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### A worktree per task

Every task gets its own branch and folder. Open terminals, files, a browser or a phone simulator in tabs,
review the changes, then merge or discard. Agent sessions keep running when you quit or update the app.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/code.png" alt="Code mode: bots and projects on the left, a task's terminal in the middle, files on the right" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### Bots with a soul

A bot is an agent plus who it is: a role, a manager, instructions, a `SOUL.md`, skills, connectors and a
budget. Describe the bot you want and Loomfox drafts one for you. Bots start clean by default, without
your personal plugins and hooks, but they keep your permission rules.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/worker.png" alt="A bot's page with its role, tasks, soul, skills and connectors" width="100%" /></td>
</tr>
</table>

- **Bots hand work to each other.** A lead creates a task, starts a bot on it and ends its turn. The
  bot finishes with `loomfox done`, and the report wakes the lead. No polling.
- **Needs you.** Approvals, questions, blocked tasks and agents waiting at a prompt collect in one list.
  Loomfox never answers an agent's permission or trust prompt for you.
- **Workflows.** Chat with your lead to draft a repeatable workflow, dry-run it, then run it on a schedule.
- **Budgets.** Each bot has a monthly limit. Loomfox warns at 90% and pauses at 100%.
- **The `loomfox` command.** Everything the app does, people and agents can do from a shell. Two bundled
  skills teach agents to use it.

## Supported agents

Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Amp · Aider ·
Factory Droid · Grok · Qwen Code · Goose · Crush · Kiro CLI · Devin CLI · Claude Agent Teams

Any other command-line agent can be added in Settings › Agents. Loomfox runs the agents you have
installed and signed in to, with their own sign-in.

## Light enough for an 8 GB laptop

Loomfox draws its own interface on the GPU instead of running a browser.

| | Loomfox 0.1.0 | Orca 1.4.286 |
| --- | --- | --- |
| Memory after launch | **101 MB** | 763 MB |
| Time to first window | **0.57 s** | 1.76 s |
| CPU to start | **0.62 s** | 8.36 s |
| CPU while idle | **0.55 %** | 2.90 % |

<sub>Measured December 4, 2026 on a MacBook Pro (M3 Max, macOS 26.2). Median of 5 launches after a warm-up, each app
with a fresh profile. Memory is the physical footprint of all the app's processes 60 seconds after launch.
Shells and coding agents cost the same in both apps and aren't counted. Your numbers will vary.</sub>

## Install

Loomfox runs on macOS today. Windows and Linux builds are in progress.

**Build from source** (needs Rust; the toolchain version is pinned in `rust-toolchain.toml`):

```sh
git clone https://github.com/loomfoxAI/loomfox.git loomfox
cd loomfox
scripts/bundle-macos.sh --install   # builds Loomfox.app into /Applications and links the loomfox command
```

Signed downloads and `cargo install loomfox` are coming with the first release.

Open Loomfox and the first-run setup asks whether you're here to start a company or to code, finds your
agents, and offers to install the `loomfox` command and its skills. Your data lives in `~/loomfox` as plain
files (TOML and Markdown), so you can read it, back it up or put it under git.

## The `loomfox` command

```sh
loomfox status                                        # folder, company, session host
loomfox task create --project web --title "Fix the signup form" --worker ren --start --agent claude
loomfox agent read <session> --follow                 # what the agent's screen shows
loomfox approval list                                 # what needs you
loomfox agent-context                                 # every command, as JSON, for agents
```

Add `--json` to any command. The full reference is in [docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md#the-loomfox-command).

## Developing

```sh
cargo run -p loomfox-app                     # the app
cargo run -p loomfox -- status               # the command
cargo test --workspace
cargo clippy --workspace --all-targets
```

The workspace is one GPUI app (`app/`) and five crates: `loomfox-core` (companies, bots, tasks, on disk),
`loomfox-agents` (the agent catalog and session records), `loomfox-term` (terminals), `loomfox-host` (the
session host that keeps agents running) and `loomfox-cli`. Architecture, build notes and test tooling are in
[docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md).

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](https://github.com/loomfoxAI/loomfox/blob/main/CONTRIBUTING.md) first; for anything larger
than a fix, open an issue so we can agree on the shape. Report security problems privately, as
[SECURITY.md](https://github.com/loomfoxAI/loomfox/blob/main/SECURITY.md) describes.

## License

Licensed under either of [Apache License 2.0](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-APACHE) or [MIT](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-MIT), at your option.
Third-party code is credited in [THIRD_PARTY_NOTICES.md](https://github.com/loomfoxAI/loomfox/blob/main/THIRD_PARTY_NOTICES.md).

Copyright (c) 2026 Digital Native, CO. The Loomfox name, logo and fox illustrations are trademarks of Digital Native, CO
and are not covered by the code license; see [TRADEMARKS.md](https://github.com/loomfoxAI/loomfox/blob/main/TRADEMARKS.md).

Agent names and logos belong to their owners; Loomfox isn't affiliated with or endorsed by them. Logos from [Simple Icons](https://simpleicons.org) (CC0).
