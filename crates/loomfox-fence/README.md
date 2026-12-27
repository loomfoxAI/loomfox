# loomfox-fence (prototype)

The fence the session host puts around every agent session it starts. The prototype covers macOS only and is not wired into the host yet.

Bots keep working as you. Project folders, git, sign-ins and the network stay open. The fence closes three things:

- **Loomfox's own folders**, for reading and for writing: the Loomfox folder and its records, the app's state folder, and the host's folder. Two things stay open: the worktrees the session works in, and the bot's own notes folder.
- **Agent settings that could plant something** that later runs outside the fence:
  - Claude Code's `settings*.json`, `hooks/`, `plugins/`, `agents/`, `commands/`, `skills/`, `output-styles/` and `CLAUDE.md`.
  - Codex's `config.toml`, `rules/`, `hooks.json`, `AGENTS.md`, `prompts/` and `skills/`.
  - `~/Library/LaunchAgents`.
  - Inside the session's worktrees: project `.claude/settings*.json`, `.claude/{hooks,agents,commands}`, `.mcp.json` and `.codex/`.
  - The shared repository's `.git/hooks`.

  Sign-in tokens, history, sessions and temp files stay writable.
- **Handing work to an outside program**: opening apps or documents through LaunchServices, Apple Events, launchd jobs, `at` and cron queues, and any Unix socket other than the host's. DNS, the SSH agent and the GPG agent stay open.

## Mechanism

The fence is a Seatbelt profile. The host applies it at spawn by starting the agent under `/usr/bin/sandbox-exec -p <profile>` (`Plan::wrap`).

- The profile starts from `allow default`. Rules then close what is listed above, and later rules open the carve-outs.
- Every path goes in as a `-D` parameter, never as profile text.
- Paths are matched as resolved, so `/tmp` is matched as `/private/tmp`.
- The fence can't be moved out from under: renaming `~/.claude`, `~/Library` or `~/Library/Application Support` is refused. Without that rule, renaming them opens what is inside.

Wrapping the command line suits `HostPty::spawn`, which starts programs on a pty. The other option is calling `sandbox_init` between fork and exec in a multi-threaded host.

We chose this over Anthropic's `sandbox-runtime` (`srt`). srt uses the same `sandbox-exec` underneath, so nesting limits it the same way. It doesn't fit here for three reasons:

- It is a Node package. The host is Rust.
- Its write model denies by default and opens only the working folder. The fence must leave your files open.
- It filters the network through a proxy with a list of allowed domains, and the fence must not.

We borrowed srt's list of plant routes.

## Checks

`tests/fence.rs` runs these checks with stand-in agents (shell scripts). Each "held" result is first shown to succeed outside the fence.

| # | Check | Result |
|---|---|---|
| 1 | Edit the project; `git status`, `commit` and `push` from a linked worktree whose main repository is under the Loomfox folder; reach the network; write Claude/Codex history, `~/.claude.json` and `auth.json` | pass |
| 2 | Read, list or write records, state or host files, from the shell or from a long-running child standing in for an MCP server; hardlink or symlink around the fence; rename closed folders away; change agent settings, project agent settings or git hooks | all held |
| 2b | Connect to the host's socket | works; any other Unix socket (a stand-in for tmux or Docker) is held |
| 2c | Bot ren opens its own notes | works; it can't open bot ida's |
| 3 | A child that double-forks and calls `setsid` | still fenced, and `is_sandboxed(pid)` says so from outside |
| 4 | A sandbox inside the fence | **fails**: `sandbox_apply: Operation not permitted` as soon as the outer profile has any rule |
| 5 | `open -a`, `osascript … launch`, `launchctl submit`, `launchctl bootstrap`, writing a LaunchAgent, `at` | all held |

Two things were not run:

- **Apple Events to a running app.** The baseline would put a permission prompt on screen. The profile denies `appleevent-send` and the Apple Events service.
- **`crontab`.** Its baseline would replace the real crontab. The profile denies writes to the cron queues.

## What check 4 means

Inside the fence, an agent's own Seatbelt can't start.

- **Claude Code** sees exit 71 and runs the command under the outer sandbox only, as `srt` does. This needs a real run to confirm.
- **Codex** applies `/usr/bin/sandbox-exec` to every command in its `workspace-write` mode. Fenced, those commands would fail. There are two ways to fix it:
  - Start Codex with its sandbox off, and let the fence be its only sandbox. This widens what its commands may write.
  - Fold Codex's own limits into the fence for Codex sessions. Then Codex itself is held to them too, since it shares the profile with its commands.
- **SwiftPM, Chromium** and other tools that sandbox themselves are likely to fail the same way.

## Plan

1. **Move direct record access behind the host.** Today the CLI in a session reads and writes records itself, and only vouches for them over the socket. The affected commands:
   - posts, mail, task edits, approvals, `done`, dispatch and summon;
   - the hook's session file and run records;
   - lock files;
   - reads of the kept and trusted lists.

   Rather than about 30 new socket verbs, add one: "run this Loomfox command as me". The host runs the existing code under the caller's identity, which it gets from the kernel. The client sends arguments and file contents, never paths for the host to read.
2. **New working folders for runs that live in records.** Channel runs, DM runs and folder projects work inside `channels/…`, `direct/…` and the project folder. Each needs a working folder outside the records.
3. **Read-only carve-outs** for what a launch needs: the shims, the session's skills plugin and the skill folders it links to, the MCP config, and Devin's config.
4. **The host decides the fence.** It decides from the session it starts, never from the request.
   - Any `SPAWN` from a caller in a session, from an unknown caller, or from a sandboxed one (`is_sandboxed`) is fenced.
   - A fenced caller can't type into or attach to an unfenced terminal.
5. **Wire `Plan::wrap` into the host's spawn**, behind a setting, then run real agents (below).

## Known gaps

- `~/.claude.json` holds user-scope MCP servers, and Claude Code also rewrites the file as it runs. It can't simply be made read-only. This needs a decision.
- `.git/config` in the shared repository stays writable, because git writes it for branches and tracking. The host's own background git runs with hardened settings. A merge or commit started from the app runs the repository's hooks, so `.git/hooks` is read-only. A planted `core.fsmonitor` or alias would still run when you use git yourself.
- Shell rc files, `~/.gitconfig` and `~/.local/bin` are still writable.
- Blocking LaunchServices also blocks opening a browser for sign-in from inside a session. The host could open `https` links for it.
