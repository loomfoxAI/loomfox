---
name: loomfox-orchestration
description: "Split work across Loomfox bots and get their results back: dispatch tasks to standing bots (each with its own memory, manager and budget), chain them with --deps, and coordinate by mail (send, ask, reply, done reports) instead of polling. Use when the user asks to split, parallelize or hand off work to Loomfox bots, to have another agent (Codex from Claude, or the other way) do a piece and report back, or when you are a dispatched agent (LOOMFOX_DISPATCH is set) and must ask a question or report with `loomfox done`. For managing the company itself (projects, bots, approvals, merging) use loomfox-cli."
---

# Loomfox Orchestration

Work in Loomfox goes to **standing bots**: named bots with a role, a manager, a monthly
budget and a memory that outlives any one session. You hand a bot a task; it works on its
own branch; it reports back with `loomfox done`. Nobody watches anybody: every hand-back is a
message, and a message wakes the session it is for.

## Who coordinates

- **The agent that split the work.** You dispatched the pieces, so their reports come to you,
  and you decide what happens next: dispatch the next step, fix something, or report up.
- **Questions you can't answer go up.** `loomfox ask` goes to whoever handed you the work; if
  they aren't running, it climbs the reporting line (`reports_to`) and finally reaches the
  user. Don't guess past a real question, and don't wait for the answer: it arrives as a
  message.
- **Approvals go straight to the user.** Anything only the user may decide (publishing,
  hiring, spending past a budget) is `loomfox approval request`, which lands in their Needs
  you inbox. Never decide one yourself.

## The loop

```sh
# 1. Split the work into tasks; later ones wait on earlier ones.
loomfox task create --project website --title "Gift card API" --worker ren
loomfox task create --project website --title "Gift card page" --worker sora --deps KTS-11
# 2. Start what is ready. Each start is a dispatch: its own session, branch and handle.
loomfox task ready --project website
loomfox task start KTS-11 --project website --agent claude
# 3. Carry on, or end your turn. Ren's `done` report arrives as a message and wakes you.
# 4. Then dispatch what its report unblocked, or report up yourself.
loomfox task start KTS-12 --project website --agent claude
```

- `--agent` is the agent the bot runs on: `loomfox worker show ren` says which (`Runs:`).
  Start a Codex bot's task with `--agent codex`.
- `--deps` takes task numbers or ids, comma separated. A task is ready when every task it
  waits for is Done, whatever its report says: read the report before you start the next one.
  `task start` refuses a task whose dependencies aren't Done; `--anyway` is only for the user's
  explicit "start it anyway".
- `loomfox dispatch list` shows running dispatches and the mail waiting for them; their
  handles are `dispatch:<n>`.
- More for a running bot: `loomfox send --to dispatch:7 --body "…"`. It arrives at the end
  of its current turn; `--interrupt` stops the turn and delivers now, for when it is going
  the wrong way.
- A session the user runs as themselves (no bot) messages any bot or session without asking,
  as "You · session N". Messaging every session at once (`@company`) or more than 20 messages
  a minute still waits for the user's approval.
- For a chain that should run again on a schedule, make it a workflow (Workflows in the app):
  its runs use this same loop, each step a dispatch whose `done` starts the next.

## When you are the bot

A dispatched session has `LOOMFOX_DISPATCH` set and a task in its prompt.

- Work on the task in your own folder and branch. Ask with `loomfox ask --body "…"` when you
  are stuck on something only someone else knows; the answer comes as a message, with a
  `[Reply: …]` line you can answer with `loomfox reply --id <id> --body "…"`.
- Finish with a report: write what you did and what is left to a file, then

```sh
loomfox done --report report.md
```

  The report is kept with the task, the task moves to Review, your memory is merged, and
  whoever handed you the work is told (which wakes them). Run it once, at the end.
- A bot paused at its monthly budget can't be started; say so instead of retrying.

## Bots multitask

One bot can hold several tasks at once, each in its own session and branch. Each session
gets its own copy of the bot's MEMORY.md (`LOOMFOX_MEMORY`); `done` merges it back. Two
sessions editing the same memory is expected: a clean merge just happens. On a conflict the
bot's MEMORY.md stays as it was and the merged text, with conflict markers, is kept in a
file for the user (or an agent they ask) to merge. Don't avoid running a bot twice
for fear of its memory.

## No-bot dispatch

Not every piece needs a named bot. A coder can start a session with no bot on the task:

```sh
loomfox task create --project website --title "Review the gift card API"
loomfox task start KTS-13 --project website --agent codex
```

That session is the user's, unnamed, shown under their own row in Bots. Its `done` comes
back to you like any other.

## Don't

- Don't poll. No loops over `task show`, `dispatch list` or `inbox`, and no `agent wait` or
  `agent read` on another bot's session: those are for people and debugging.
- Don't type into another session's terminal (`agent send`, `agent keys`); use `send`.
- Don't merge a bot's branch before reading its report and `task diff`.

## Environment

A Loomfox session has these set; commands read them, so you rarely pass the flags yourself.

| Variable | What it is |
|---|---|
| `LOOMFOX_COMPANY` | The session's company. Commands use it when `--company` isn't given, so they work with several companies. |
| `LOOMFOX_DISPATCH` | The dispatch number, when the session was started on a task (`dispatch:<n>`). |
| `LOOMFOX_FOX` | The bot the session runs as (unset for the user's own sessions). |
| `LOOMFOX_TASK` | The task it works on. |
| `LOOMFOX_PROJECT` | The task's project. |
| `LOOMFOX_MEMORY` | This session's copy of the bot's MEMORY.md, merged back at `done`. |
| `LOOMFOX_SESSION` | The session file; set in every Loomfox session. |
