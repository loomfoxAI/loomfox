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
- Every path goes in as a `-D` parameter, never as profile text. The one exception is the GPG agent's socket pattern, which is escaped.
- Paths are matched as resolved, so `/tmp` is matched as `/private/tmp`.
- The fence can't be moved out from under: renaming `~/.claude`, `~/Library` or `~/Library/Application Support` is refused. Without that rule, renaming them opens what is inside.

Wrapping the command line suits `HostPty::spawn`, which starts programs on a pty. The other option is calling `sandbox_init` between fork and exec in a multi-threaded host.

We chose this over Anthropic's `sandbox-runtime` (`srt`). srt uses the same `sandbox-exec` underneath, so nesting limits it the same way. It doesn't fit here for three reasons:

- It is a Node package. The host is Rust.
- Its write model denies by default and opens only the working folder. The fence must leave your files open.
- It filters the network through a proxy with a list of allowed domains, and the fence must not.

We borrowed srt's list of plant routes.

## Checks

`tests/fence.rs` runs these checks with stand-in agents: shell scripts, an isolated home and Loomfox folders, and `PATH=/usr/bin:/bin`. No real agent runs. Every route the fence is expected to hold is first run outside the fence, in a world of its own, and must work there.

| # | Check | Result |
|---|---|---|
| 1 | Project and git | Edit the project; `git status`, `commit` and `push` from a linked worktree whose main repository is under the Loomfox folder: **pass** |
| 1 | Network and agent files | Reach the network; write Claude/Codex history, `~/.claude.json` and `auth.json`: **pass** |
| 2 | Records, state and host files | Reading, listing or writing them is **held**, from the shell and from a long-running child standing in for an MCP server |
| 2 | Getting around the rules | Hardlinks, symlinks, renaming a closed folder away, moving a made-up `.claude` into place, other letter case, replacing a worktree's `.git` file: all **held** |
| 2 | Settings and hooks | Changing agent settings, project agent settings, git hooks or LaunchAgents: **held** |
| 2b | Launch files | The session can run its shims and read its skills, including through links; changing them is **held** |
| 2c | Sockets | The host's socket and the session's own sockets (temp folder, worktree) **work**; a socket of any outside program (a stand-in for tmux or Docker) is **held** |
| 2d | Bot notes | Bot ren opens its own notes; bot ida's are **held** |
| 3 | Children | A child that double-forks and calls `setsid` stays fenced, and `is_sandboxed(pid)` reports it from outside |
| 4 | Nested sandbox | **fails**: `sandbox_apply: Operation not permitted` as soon as the outer profile has any rule |
| 5 | Outside programs | `open -a`, `osascript … launch`, `launchctl submit`, `launchctl bootstrap` and `at`: all **held** |
| – | setuid programs | `ps`, `top`, `at`, `crontab`, `sudo` and `su` don't start inside any sandbox; `pgrep` works |

Two things were not run:

- **Apple Events to a running app.** The baseline would put a permission prompt on screen. The profile denies `appleevent-send` and the Apple Events service.
- **`crontab`.** Its baseline would replace the real crontab. It is setuid, so it can't start inside the fence anyway.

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

   One verb, "run this Loomfox command as me", could replace about 30 new ones. The host runs the existing code under the caller's identity, which it gets from the kernel. The client sends arguments and file contents, never paths for the host to read.

   The verb needs one limit. Commands that run a repository's programs (`task start`, `task merge`, `agent launch`, worktree setup) must run those programs inside the caller's fence, or stay outside the verb.
2. **New working folders for runs that live in records.** Channel runs, DM runs and folder projects work inside `channels/…`, `direct/…` and the project folder. Each needs a working folder outside the records.
3. **Read-only carve-outs** for what a launch needs: the shims, the session's skills plugin and the skill folders it links to, the MCP config, and Devin's config.
4. **A temp folder of the session's own**, set as `TMPDIR`.
5. **The host decides the fence.** It decides from the caller and from the session it starts, never from the request.
   - Anything started for a caller in a session, an unknown caller, or a sandboxed caller (`is_sandboxed`) is fenced.
   - A fenced caller can't attach to, type into or end a terminal that isn't its own.
   - Until this is in place, wrapping spawns in the fence isn't a fence: one request on the socket starts a program outside it.
6. **Wire `Plan::wrap` into the host's spawn** behind a setting, then try it with real agents.

## Known gaps

- `~/.claude.json` holds user-scope MCP servers, and Claude Code also rewrites the file as it runs. It can't simply be made read-only. This needs a decision.
- **`.git/config` in the shared repository stays writable**, because git writes it for branches and upstreams.
  - A fenced bot can set `core.hooksPath` or a filter driver there.
  - The app's own background git overrides these.
  - A merge or commit the app runs for you in a trusted repository uses them, outside the fence. So does git you run yourself.
  - Fix: the host overrides `core.hooksPath` and the repository's filter drivers whenever it runs git in a repository a bot can write.
- **Repositories that track `.claude/`, `.mcp.json` or `.codex/`** can't be checked out or merged from inside the fence when those files differ. The fence refuses to replace them. The choice is to keep them read-only, which breaks those repositories, or to leave them writable as a known gap.
- **setuid programs** can't run inside the fence: `ps`, `top` and `sudo`. Agents use `ps`, so the host may have to answer for it, or the agents use `pgrep` instead.
- Shell rc files, `~/.gitconfig` and `~/.local/bin` are still writable.
- **Blocking LaunchServices** also blocks opening a browser for sign-in from inside a session. The host could open `https` links for it.
- **SSH agents at other paths**, such as 1Password and Secretive, need the session's `SSH_AUTH_SOCK` passed in `sockets`. Only the launchd agent is allowed by default.
