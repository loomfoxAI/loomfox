# Loomfox (desktop app)

One desktop app with three modes: **Companies** (Slack-like AI companies of bots), **Code** (an
agent development environment, Orca-style) and **Market**. This repository is the skeleton, with
the Code mode shell first. It is written in Rust with [GPUI](https://www.gpui.rs) and
[hyuskui](https://ui.hyuskui.com) components.

## Layout

A Cargo workspace: one app, one command-line tool, and the crates both are built from.

```
Cargo.toml              workspace; pins GPUI to the Zed commit hyuskui is tested against
rust-toolchain.toml     Rust 1.100.0, the version that Zed commit builds with
app/                    package and binary `loomfox-app`: the GPUI window
  src/main.rs           opens the window (1440x900, transparent titlebar)
  src/shell.rs          Shell state, actions and the render dispatch (see "The window" below)
  src/shell/            the UI by atomic design, one folder per layer:
    templates/          each mode's frame: companies.rs (Companies' sidebar and pages),
                        code_mode.rs (top bar, rail, sidebar, main column, right panel)
    pages/              whole screens: company home, task page, channels, hire, settings,
                        new company, onboarding
    organisms/          parts with their own state: projects, agent cards, task rows (tasks.rs),
                        menus (menu.rs: the + menu and Agent settings), the terminal
                        (terminal_view.rs), diffs, files, viewers
    molecules/          small shared pieces: a bot's badge and folders (foxes.rs), project
                        tiles, portraits
    atoms/              Loomfox's own smallest pieces: status lights, illustrations, agent logos
    live.rs             changes made outside the app (the CLI, agents) show up live
  src/data.rs           what the shell shows: companies, code projects, foxes and their
                        folders, from loomfox-core and git
  src/tokens/           design tokens: brand.rs (brandbook colors the theme has no slot for),
                        fonts.rs (bundled Inter and JetBrains Mono; IBM Plex Mono if installed),
                        theme.rs (hyuskui theme, edited toward the brandbook), icons.rs
                        (hyuskui's Lucide icons)
  src/ui/               hyuskui components (button, badge, avatar, tabs, tooltip, kbd,
                        scroll_area, progress, separator, popover, dropdown_menu, dialog,
                        input, label, switch, checkbox, textarea), copied in
                        and yours to edit
  assets/fonts/         TTFs and their licenses (SIL OFL 1.1)
crates/loomfox-core     no UI: the ~/loomfox folder as data
crates/loomfox-agents   session types, the sessions/*.jsonl format, and `loomfox hook`
crates/loomfox-term     terminals: a PTY and screen state (alacritty_terminal), key and color helpers
crates/loomfox-host     the session host (`session-host`), its client, and how agents are launched;
                        `actions`: deciding, replying and posting, shared by the app and the bridge
crates/loomfox-bridge   what a paired phone may see and do (`loomfox bridge`): an allowlist,
                        and the encrypted phone link (pairing, Noise, listener; see BRIDGE.md)
crates/loomfox-link     the phone's side of that link: wire format, pairing code, client; no
                        Loomfox or GPUI crates, so the phone apps build it for their targets
crates/loomfox-machine  `loomfox-machine`, the Cloud computer's entrypoint: enrolls with Cloud, runs
                        the session host headless, heartbeats while sessions run (not published;
                        the image is machine/Dockerfile, see machine/README.md)
crates/loomfox-testenv  a temporary home folder for test binaries (tests only)
crates/loomfox-cli      package and binary `loomfox`: the command line (see "The `loomfox` command")
skills/                 the agent skills `loomfox skills install` writes; crates/loomfox-core/skills/ is a
                        copy for crates.io, checked by a test (copy skills/ over it after an edit)
scripts/                bundle-macos.sh builds and installs the app and the command; release-macos.sh
                        zips it for a release
```

The app and the command share everything below them: data goes through loomfox-core, sessions
through loomfox-host, so a task made with one is a task in the other.

### loomfox-core

Reads the `~/loomfox` folder described in `~/loomfox/README.md`:

- `Loomfox::open(root)` then `globes()` then `companies()` then `projects()` and `foxes()`, then
  `Project::worktrees(&fox_names)`, plus `sessions()`, `channels()` and `repo()`.
- Every listing tolerates missing pieces: a missing folder is an empty list, and a missing or
  broken `*.toml` falls back to the folder name. Hidden entries (`.DS_Store`, `.git`) are skipped.
- **Fox folders.** In the app a fox simply works on a project; the folder and branch are hidden.
  Each fox gets one folder per code project, `worktrees/{fox}/`, a git worktree on the branch
  `{fox}`:
  - `Project::fox_folder(fox, &foxes)` returns `worktrees/{fox}/`. Failing that, it returns the
    first older `worktrees/{fox}-{branch}/` folder, by name. That older shape is split against
    the company's fox names, longest first, so names with `-` work. It is still read but no
    longer created.
  - `Project::ensure_fox_folder(fox, &foxes)` returns the folder, creating it on first use with
    `git::add_fox_worktree`. That runs `git worktree prune`, then
    `git worktree add -b {fox} worktrees/{fox} {current branch}`. If the branch `{fox}` already
    exists, it checks that branch out without `-b`. Git's message is returned on failure. One
    case where git refuses is a branch `{fox}/…`, which blocks a branch named `{fox}`.
- **Firing a bot** (`fire::fire(company, id, &Plan, trash)`): `fire::holdings` lists what it has
  (open To do/Doing/Review tasks, direct reports, workflow steps naming it, whether it leads the
  company or projects). Firing hands its open tasks, its workflow steps (`workflow::set_step_who`,
  not validated, so other dangling steps don't block it; a "by where" step drops it or swaps in
  the successor) and the projects it leads to the successor (a bot, or you); its reports go to
  the new lead when it led the company, else to the successor, and one that would close a circle
  goes to its manager. Firing the company's lead needs a new lead (`Plan::new_lead`, written as
  `lead` in `company.toml`) unless it is the last hired bot; then no lead is left. You can't
  take workflow steps while another bot could. A pending hire is declined, not fired. Its
  folder moves to the Trash (`project::trash_dir()`, as workflows do) as `fox-{id}`; a record
  of each change is kept in `fired/fox-{id}.toml`. Only the toast's Undo (`fire::undo`, from
  the record `fire` returned, in the company it was fired from with its record unchanged and its
  folder directly in the Trash) brings it back; after that it stays in the Trash and you hire
  again. Firing takes back the bot's folder grants (`folder-grants.json`), sweeps the Claude
  Code trust nothing else stands behind, and takes it off project-folder entries (one that
  stood on it alone is taken back). Revocation fails closed: an unreadable ledger
  (`folder-trust.json`) or Claude Code file is an error and nothing is written; a missing home
  folder counts as failed; the firing still completes and names the folders to remove in
  Settings › Access. Its grants and ledger entries are dropped even then; a ledger entry left
  standing on no bot whose take-back failed is marked `pending_revoke`, retried by every sweep,
  and listed in Settings › Access with Remove (`folder_trust::left_trusted`). `trust_claude_for`
  reads the ledger before touching Claude Code's file, and takes the trust back if recording it
  fails. Undo refuses while any grant or ledger entry for the id is left. `loomfox_wrote` reads every company's ledger (Claude Code's file is the
  user's), and an unreadable one counts as Loomfox's. Undo clears `trust_folders` and
  `trust_projects` in the Trash copy, checked by re-reading it, before the folder moves back,
  and gives no grant or trust back (the bot asks again through Allow; the notice says how many
  it had). It restores a workflow
  step only while the workflow's `updated` and the step's title, rule and assignee are as
  firing left them (the others are named in a notice). A new bot can't take a fired bot's id
  while its record is kept. The sheets and Undo close on a switch of company or globe. The app
  stops its sessions and refuses while a decision on one of its approvals is in flight. The
  Fire sheet opens from the bot page header, its Profile card, its Bots row ⋯ and the org chart
  ⋯ (`Shell::open_fire_sheet`, which chat actions use too); Make lead from the bot page header,
  the same menus, and the org chart header's "Leads: …  Change" (`Shell::open_make_lead`).
- `fox::create_fox(company, &NewFox)` writes `foxes/{name}/`:
  - `fox.toml`, with the same fields and order Loomfox uses: name, role, reports_to (`GOD` or a
    fox), model, connectors, and `[portrait] file`;
  - `skills/`, with the chosen skills copied in (a skill folder whole, a loose `.md` as a file);
  - `memories/MEMORY.md`, starting `# Memory`, followed by the first memory if one was given.

  `fox::validate_name` allows lowercase letters, digits, `-` and `_`. The name must start with a
  letter or a digit and must not already be used in the company.
- `browser::browser(company, fox)` reads what a worker may do in the Loomfox browser, from
  `[browser]` in its `fox.toml`: `sites` (`[{ host, access }]`, access `own` = allowed, `ask`,
  `never` = blocked), `other_sites` (`ask` or `never`), `ask_each_password`,
  `pause_for_password`, `sign_ins` (`[{ host, username }]`; each password is in the macOS
  Keychain, service `Loomfox browser sign-in`, never in the file), and `[browser.actions]`
  (`read`, `click`, `fill`, `send`, `pay`, `download`, each `own`, `ask` or `never`). Missing keys default to reading, clicking and filling
  on its own, asking before sending, paying and downloading, and asking before opening any
  unlisted site. Paying and unlisted sites can't be set to `own`; the setters refuse it and the
  reader treats a hand-written `own` as `ask`. `always` (`[{ host, action }]`) lists the actions
  the user allowed on one exact host with "Always on this site" (`browser::always_on_site`, only
  from that button); the worker then takes them there without asking, unless the site or the
  action is set to `never`. Paying is never added. `add_site` takes a host or a URL and keeps only the
  host (lowercased, without `www.`). A bot page's **Browser** tab edits these; in its Add a
  site field, Return adds the site, and a site that can't be added shows its error under the field.
  A listed site covers its subdomains (`example.com` covers `shop.example.com`), the most
  specific entry winning; an IP address matches only itself. `Browser::check(host, action)`
  says go, ask (the site asks first, the action asks, or both) or refuse.
- `browser::gate(company, request)` applies those rules to one step a bot wants to take (its
  action, page URL, a few words of detail, task and project). Only http and https pages have a
  site (`about:blank` needs none; other schemes are refused). A step that asks goes ahead only
  with an approved `browser` approval (`approval::Kind::Browser`, its step in a `[browser]`
  table: `fox`, `action`, `host`, `url`, `detail`, `used`). One approval is one step of that
  action on that site and task (`approval::mark_used` takes it), whether the site asks first,
  the action asks, or both: Allow once means once, so the next step there asks again
  (`approval::give_back` returns it when a sign-in then waits for the user). The pages an
  approved step leads to may stay on its site unless reading pages asks or is blocked
  (`browser::approval_opens`). Without
  one, gate files the approval (or returns the one already waiting); a step declined in the last
  day (`DECLINED_SECS`) is refused instead of asked again. Gate never
  approves anything. `browser::STEPS` maps steps (`open`, `read`, `back`, `click`, `fill`,
  `send`, `pay`, `download`) to the action whose rule they follow. `log_step` appends each step
  (`ts`, `step`, `action`, `url`, `detail`, `task`, `outcome` done/asked/refused/failed,
  `approval`, `note`) to `foxes/{id}/browser.jsonl`, and `steps(company, fox, task)` reads them.
- You browse as well as bots: an agent session of your own (no `LOOMFOX_FOX`, no bot in its
  session file) drives the browser as `GOD` (`fox::GOD`), the id every `browser::` function
  takes for you. Your rules are the same `[browser]` table, in the company's
  `you/browser.toml` (absent: the bots' defaults), your steps go to `you/browser.jsonl`, and
  your browser approvals are filed with `requested_by` and `[browser] fox` = `GOD` (shown as
  "You"); "Always on this site" writes your `always`. Settings › You › **Browser** edits your
  rules with the bot page's Browser section (`ws_browser`, given your rules; there each choice
  is written at once, on a bot's page it waits for Save). `you/` is made on first use and refused
  if it is a link. A bot's session can't browse as you and yours can't name a bot; outside a
  Loomfox session `--worker` (or `LOOMFOX_FOX`) still names the bot. In the app the driver is
  `Driver { fox: None, .. }`, and its Browser tab opens in the You row of the folder the
  session runs in (`dir` in the request), else your first You row. A task of yours (no bot)
  shows its Browser tab on the task page as yours, under your rules.
- `Scope::new(globe, company, fox)` resolves:
  - `skills()`: one entry per name, the most specific level winning (fox, then company, then globe).
    A company or globe skill named in the fox's `fox.toml` `skills_off = [...]` is left out; the
    fox's own skill of that name never is.
  - `memories()`: every memory file at every level, fox first. Memories are all loaded; they don't
    shadow each other.

  Both list files only. Reading them is the agent's job.
- `skill_library` is a company's skill library, for Companies › Skills:
  - `library(company, globe, home)`: every company and globe skill (the company's wins a name),
    with its description and version (`version:` in `SKILL.md`'s front matter, at the top or
    under `metadata:`), and its `Source`. **skills.sh**: the entry links into the skills.sh
    library (`~/.agents/skills/{name}`) and `~/.agents/.skill-lock.json` names it (`skills::LockEntry`
    now also reads `sourceType`, `sourceUrl`, `skillPath`, `commit` and `installedAt`).
    **Git**: the skill's folder is the top of a git checkout (shown as GitHub for github.com).
    **Local**: anything else.
  - `check(skill)`: skills.sh clones the repository's tip (shallow, no checkout, hooks off) and
    compares the skill's folder there with the installed files by git blob id; git fetches
    `origin` and counts the commits the branch is behind. Either reports the new `version:` when
    it has one. Local has nothing to check. `update` runs `npx skills add {source} --skill {name}`
    again, or fast-forwards the checkout.
  - `find(home, query, path)` runs `npx skills find` and parses its lines (`owner/repo@skill N
    installs`). `add_found` installs one skill with the skills CLI and links it into the company,
    `add_git` clones a URL into `skills/{name}` (it must have `SKILL.md` at its top), and
    `add_folder` copies a folder.
  - `give(company, fox, name, on)` edits `skills_off`; `remove(company, name)` removes the
    company's skill (a link, or the company's own folder) and forgets it in every `skills_off`.
  - `files(skill)` lists a skill's files (hidden ones and `.git` skipped, at most 500).
- `globe_new::create(root, &NewGlobe)` makes `globes/{slug}/` for a new globe: `globe.toml`
  (`name`, `account`, `[avatar] hue`) and `companies/`. `slug(name, taken)` lowercases the name,
  turns anything else into `-`, and adds `-2`, `-3` when taken. What goes inside is `Contents`:
  - `Empty`;
  - `CopyFrom(globe)`: that globe's `skills/`, `foxes/` and `agents.toml`. Companies, memories and
    sign-ins stay behind. A skill that is a link stays a link only when it points into the source
    globe or a skill library (`~/.agents/skills`, `~/.loomfox/skills`); other linked skills are
    skipped and listed in `Made::skipped`. Everything else is copied with `fs::copy_fresh`, so no
    link reaches the new globe;
  - `Folder(path)`: a globe folder from elsewhere, copied the same way. A source that is itself a
    link, or that holds the globes folder, is refused.

  A failed copy removes the half-made folder. `set_identity(globe, name, hue)` rewrites the name
  and hue of a globe that exists. `Globe::name()` reads `globe.toml`'s name, else the folder;
  `Globe::hue()` reads `[avatar] hue` (0, amber, when unset).
  `rename(globe, name)` changes only `name` in `globe.toml` (the folder and account stay; an
  empty name is refused, a duplicate is allowed). `trash(root, account, active, trash_dir)` moves
  `globes/{account}/` into the Trash under a free name and never deletes. It refuses the active
  globe, the last globe, an account with a slash or dots, and a folder that is a link or lies
  outside `globes/`.
- `problem` keeps a company's problem statement in `problem-statement.md`: a `+++` header with
  `status = "draft"|"approved"` and `lead = "<bot id>"`, then `## Goal`, `## In scope`,
  `## Out of scope` and `## Done looks like` (600 characters each at most; other headings are
  ignored). The CEO's kickoff reply may carry a `problem` object (`goal`, `in_scope`,
  `out_of_scope`, `done`); `file_kickoff` writes it as a draft, never over an approved
  statement. `approve` marks it approved.
- `channel` reads and writes `companies/{company}/channels/{name}/` (`channel.toml` and
  `messages.jsonl`):
  - `channel.toml` has `name`, `purpose`, `goal`, `project`, `members`, `created` and
    `unmentioned`: `"everyone"` (the default, left out of the file) sends your post that
    @-mentions no one, outside a thread, to every hired bot in `members` (`channel::everyone`;
    the post records `to_all`, and each bot is told to answer only if it's theirs); `"lead"`
    sends it to the channel's lead instead. An old `"called"` or `"nobody"` reads as
    `"everyone"`: older apps wrote them for channels where nobody answered an untagged post, and
    an untagged post always reaches the bots now.
    The lead is `channel::pick_lead`, the one rule core, the composer and workflow chat share:
    the channel's project's `lead` when that is a hired bot, else the company's `lead` in
    `company.toml` (set by Make lead, `org::set_company_lead`) when that is one, else your top
    bot (reporting to you, or to a bot that isn't there), a CEO first. Changing the lead fires
    nobody and moves nobody; it only changes who `pick_lead` names. Your reply in a thread that @-mentions
    no one goes to the bots in that thread (`channel::thread_bots`: those who posted in it,
    else those called in it), whatever `unmentioned` says. The composer says who will answer
    before you send ("Morgan answers"; in a thread, under the box), and in orange when no one
    will. It never says "Nobody answers" while a bot is hired: then it says "@-mention a bot to
    have it answer", and "Nobody answers yet: hire a bot" only with no bot hired. An empty channel
    says the same ("No messages yet. Post here and Reed, Riley and Sage answer, or @-mention one
    bot.", `channels::empty_line`). Your post shows in the stream as it goes
    (dimmed, "Sending…"; the box clears at once) and stays there with "Not sent · Retry" if it
    fails. A bot your mention woke shows where its answer will come: "Starting up · reading
    #name" until its run's session file has something in it, then "Thinking · 12s" from the
    run's start, until it posts in the thread or its run ends.
    `task_updates = true` (New channel's "Post task updates here", left out when off) has
    Loomfox post "ALX-11 is in review: <title>" there when a task starts, goes to review or is
    done (`task_update`, called where `task` logs those to the activity feed), for tasks of the
    channel's project and tasks its posts name. "Needs you" is not posted: it is read off a
    session's state, not logged when it happens.
  - A post in a thread has `thread` and stays in its thread; `Post::in_channel()` (no `thread`)
    says whether a post is shown in the channel. Old replies with `also_in_channel = true` (the
    removed "Also send to #channel") still load and show in their thread only.
  - `invite(company, channel, bot)` adds a hired bot to `members` once.
  - Approvals asked in a channel (`channel` in the approval: `approval request --channel`,
    `worker create --channel` from a bot, or by default the channel whose post woke the
    asking run, `dispatch::for_session`) show in its stream at `created`, under the bot that
    asked (`organisms/chat_cards.rs`, `stream_cards`): a hire as "Ivy · copywriter" with
    reports to · runs on · budget, Details and Hire Ivy; any other kind with its title, first
    summary line, Preview (the approval page) and Approve. Once decided the buttons give way to
    a task-state badge (Hired, Approved, Declined, Sent back, Not now). An approved hire adds
    "Ivy joined the team" from Loomfox at `decided_at` (never above its ask), with Profile and
    Say hi (fills the box with `@Ivy `). Details opens the proposal at the right in place of
    the channel's side panel: why the asker suggests it, reports to / runs on / budget, the
    first paragraph of its SOUL.md with Open soul.md, skills, connectors, then Not now (snooze
    a day, not decline: declining trashes the pending bot) and Hire. Nothing is shown that the
    approval and the pending bot's folder don't hold.
  - Every change to an approval is made with its company's lock held (`record_lock::RecordLock`): the file
    is read, checked, changed and replaced by one writer at a time, among the app, the host and
    every `loomfox` command. The first answer stands and a later one is refused, so a new change
    checks what it depends on inside `approval::edit`, never on a copy read before. A change that
    can't get the lock in 5 seconds (a tenth of one on the app's drawing thread) writes nothing and
    says so. The locks are a fixed set of files in Loomfox's state folder (`locks/`), made by the
    app and the host and opened only to read, so a sandboxed bot can lock them. Two records can
    share one, so no thread takes a second (debug builds stop on it). Tidying at launch
    (`merge_folder_asks`) tries once (`RecordLock::try_take`): it never waits, nor counts towards
    a click's tenth of a second. An approval's file changed by
    hand in an editor isn't locked: a change of Loomfox's at that moment can replace yours.
  - An answer is carried out in steps (`approval/outcome.rs`). Under the lock it is saved with an
    `[outcome]` of `state = "doing"`, the pid and the start time of the process carrying it out
    (`platform::process_born`: pids are used again), and what the decision does by itself (a hire
    joins or goes to the Trash, a connector is given) is done. The rest runs after the lock is let
    go: a held message (`[outcome] to`/`sent` list its mailboxes and those that have it; each mail
    has a fixed id, `mail::post_once`, so it is never put in a box twice), telling the one who asked
    (once, also by fixed id), the task and its run. Done clears `[outcome]`.
    - Nothing done (it was refused before anything changed, or all of it was undone): the request
      waits again, and the try is kept in `[[tries]]` (who, when, the answer and its note, why).
    - Partly done, or not done after something changed: the answer stands, `state = "failed"`
      with the reason. A second answer is refused ("already decided").
    - Read back, `doing` is worked out (`Approval::carried`): its process is alive, so it is still
      being carried out, however old; that process is gone, so it is unknown; it can't be
      checked (no start time, or the system won't say), so it says that. Nothing reruns by itself.
    - Needs you lists failed, unknown and can't-check answers (`Approval::needs_you`) with Open;
      the approval page says how far it got ("The message went to 3 of 5") and has Try again, or
      Try again anyway when it isn't known. `loomfox approval retry N` does the same, with `--yes`
      when it isn't known. Only you: a bot's `loomfox` is refused, and so is the phone. A retry
      takes the record under the lock first (`outcome::take_up`), refuses if it changed since it
      was shown, and runs only what isn't done: mail already in a box, the bot already told, the
      run's task already made (found by its "Run {workflow}/{run}." line) aren't done again.
    - A command request's answer is saved as being told; once its hook has the answer it is
      cleared (`command::heard`). Cut short before that, it times out as declined (with a try
      kept), as the bot was never told yes. Command and folder requests can't be tried again.
      If the answer can't be written for the hook, the request waits again, and an Always
      allow rule that answer made is taken back (one there before stays). If it can't wait
      again either, it stays allowed with `state = "failed"`, and the hook's wait, once over,
      settles it as declined.
    - A Loomfox from before this reads `not_started` and not `[outcome]`: while an answer isn't
      done, `not_started` says "Loomfox can't tell whether this was carried out. Check before you
      do it again." (hidden by this version). If that Loomfox saves the file, `[outcome]` and
      `[[tries]]` are dropped and only the line is left, which that app may clear later: it can then
      show the answer as carried out. This gap is accepted.
    - Debug builds only: `LOOMFOX_TEST_STOP_AT=answer-saved|held-sent|told|started|run-task`
      stops the process there, for the tests that kill it partway (`outcome::stop_here`; a
      release build has no such check, and the name isn't in its binary).
  - A task's file is changed the same way: every setter goes through `task::update`, which
    takes the task's lock, reads the file, applies the change to what it says now and writes it
    back; what that sets off (the activity log, channels) comes after the lock is let go. So the
    app, a bot's `loomfox` and the host can change one task at once and each change stays: an
    append (`task edit --append`) adds to what is there, and a label or a dependency you add or
    take off is added to or taken from the list as it is now, so one added meanwhile elsewhere
    stays. Deleting a task moves its file under the same lock, so an edit that read it just before
    can't write it back. A folder from before tasks gets one file however many change it at once.
    A change that can't get the lock writes nothing and says "This task is being changed
    elsewhere in Loomfox, so nothing was saved. Try again." A task file changed by hand in an
    editor isn't locked: a change of Loomfox's at that moment can replace yours, or yours its.
  - A channel's settings (`channel.toml`: project link, members, archived, kept) are changed the
    same way, in `channel::edit`: under the channel's lock, on what the file says now, never on
    the copy the caller read before. A channel whose file is gone says so and isn't made again.
  - What follows a decision is one path for the app (approval page, chat cards, Approve plan)
    and `loomfox approval approve|request-changes|decline`: `decided::follow_up` (core) writes
    it, `loomfox_host::decided::start` starts its runs. An approved plan step (a kickoff's
    "Start: …", `plan`/`step`/`assignee`) becomes a task as the bot that asked would make it:
    the step's title, its channel's goal, in the approval's project (else its channel's, its
    goal's one project, the company's only one), given to `assignee`, `by` the asker, with
    "From approval #n." in its body; `approval.task` links it, so approving or re-running never
    makes two. The assignee starts on it through `summon::start` (its refusals, trust and hooks).
    A change asked, a decline, a note, or a step nobody can take (no assignee, a bot gone or
    not hired, no one project) goes to the asker as mail, once (`told`); an asker with no run
    going is woken with it. A run that couldn't start says why in `not_started`. A start
    asks for the session host before its task moves to Doing, and a run that still doesn't
    start (it can't be set up, held for folder trust or a macOS block, changed since you
    approved it) moves the task back where it was (`task::unstart`, only while it is still in
    Doing); Allow on a held start moves it to Doing again. An agent that starts and exits at
    once still counts as started: the task stays in Doing with a Failed session. The approval
    page's outcome says only what these fields hold ("Reed made CON-5 and gave it to Theo").
  - A connector ask (`loomfox connector request ID --access read|ask|write --why …` from a
    bot, or from your own session or shell as you with `--for BOT`: connectors go to bots, and
    it still waits for your decision; `Kind::Connector` with `[connector] id/fox/access`; only ids in the bundled connectors
    list) shows as "Connect Notion · for Wren · asks before changing" with Not now (snooze) and
    Connect. Connect is `approval::decide` Approved, which adds the connector to the company
    from the list (or shares the globe's), gives it to the bot and sets its access level, the
    same calls as the Connectors page and the bot's Connectors tab. Loomfox then posts "Notion
    connected · by you · Wren, asks before changing" with Permissions (the bot's Connectors
    tab). There is no OAuth step in Loomfox, so nothing is shown between Connect and connected.
  - A bot's dispatch run shows its work in the channel (`organisms/run_trace.rs`, from
    `run_trace` over `data::DispatchView`, the company's dispatch runs with a channel or
    handed out by a bot). While it works and hasn't posted, under its woken row; once it
    posted, under its newest post of the run; a run that posted nothing, in its summary card.
    Done work folds into one line ("Thought for 6s", "Ran `cargo build` 18s", "Read the
    project files · 4 steps", "Used 3 sources"); what runs or failed stays open, a failed
    command with its whole command (wrapped), its output, its error lines in red and a plain reason when the cause is obvious.
    Every open step has Copy (its `$ command`, output, exit code and time) and the trace ends with Copy log (the run's whole log); both say Copied for a moment. The plan reads "Plan: {task} · 2 of 4
    done", the running step in its present tense. A call the agent asked you about shows as
    "Run `rm -rf dist`?" with Answer (the same Needs you entry and action as the session's
    question; Loomfox doesn't answer it for you), then "Ran … approved by you" or "Didn't run
    … denied by you" (plain "Didn't run …" when the run ended before anyone answered). A test
    command a runner wrote shows "Ran `cargo test` · 12 passed" folded, or "Ran 5 tests, 1
    failed" open with each file (a failing one open with its tests and what failed), then
    "Failed: TypeError: …" with its stack frames, the framework's folded into "9 framework
    frames". Codex runs show their trace from their rollout. Work it handed to another bot (`dispatch --by`) shows nested as "Fern is
    working on it · ALX-14 · from Wren" with Fern's last steps, then "Fern finished ALX-14"
    with a link to the task page. The name row has "11% context" (hover: tokens used of the
    window); a live run has "Working for 3m · step 3 of 4" with Stop (the run's stop), unless a
    task card in the channel already shows that run. On hover a bot's post shows Copy (the message's text; its tooltip says Copy message) and, once
    its run ended, "Run 3 · 14m · 41k tokens · $0.62"; a failed run has a Failed badge by its
    name. Fenced code in a post shows as a code block with its language and Copy.
  - Skill changes (`loomfox worker skill add|remove BOT NAME…`, `loomfox company skill
    add|remove NAME…`; `--copy` to copy instead of link, `--channel`) post with `skills: {to,
    added, removed}` (`channel::skills_changed`) in the run's channel, by the bot whose session
    it is (Loomfox for yours). The stream folds a run's changes (same `by` and `run`; without a
    run, changes in a row) into one card at the first (`chat_cards::skill_groups`,
    `merge_skill_changes`): "Skills added · 2 bots · 10 skills" with Done, a row per bot (the
    company as "Company") with three chips, +N and the count, "N skills in the company
    library", Open {first bot}'s Skills and Company library. Rows open that bot's Skills &
    memories tab. `loomfox worker show` lists a bot's own skills with linked or copied.
  - Budget warning: once a bot passes its budget's alert (`[budget] soft_alert_pct`, the
    `budget_alert` that `note_budget_alerts` writes to the activity log, once a month), its DM
    with you shows Loomfox's "Wren is at 80% of this month's budget · $48 of $60 · resets Jan
    1" at the time of the alert, with Raise budget (the bot's Budget tab). `FoxView.budget_alert`
    is this month's alert only: budgets run by calendar month, so last month's warning is gone
    with the reset. The percent and amounts are the bot's budget now, not when it was posted.
  - Run summary and Failed: a run a channel's post woke (`dispatch::Run.channel`) shows in that
    channel once it ended (`loomfox done`, else its program exited), under its bot at that time
    (`HomeView.channel_runs`, `data::channel_runs`; usage over every month through
    `usage::with_usage`). Its word is the bot page's (`task_state::run_outcome`): "Done · Run 3
    · 14m · 41k tokens · $0.62", with only what was recorded; the card opens the run on the
    bot's Runs tab. A failed one reads "Run 12 failed · exit 1" with what its hooks last said
    it was doing (else the same line) and Open log (the same run). No Retry: nothing re-runs a
    dispatch.
  - `ask(…, choices, …)` is a run's question to you (`loomfox channel post … --choice A
    --choice B`, at most 4 one-line answers): the post keeps its `choices` and calls you
    whether or not it says `@you`, as a `question` message in Needs you. Every run's post keeps
    its `run` (dispatch number). `asked_mail(waiting, channel, post)` finds the message a post
    calling you left in your mailbox. Under such a post, while that message waits and you
    haven't written in its thread since, the channel shows "Fern asks you", a button per
    choice, Reply… (opens the thread's box) and "Also in Needs you · ALX-11 is waiting on this"
    (a task the post or its thread names). A choice posts as your reply in the thread; any
    reply of yours in the thread also answers each such message there (`orchestrate::reply`,
    then delivered to the live run), which takes it out of Needs you.
  - A channel counts the sessions that worked in it: the runs that posted there (`run` on
    their posts) and the runs a mention there woke (`dispatch` runs with `channel`). The header
    says "N sessions", a run's post says "session N" (its run's place among them, oldest
    first) and each member in the panel says how many were its own. A word in a post that
    reads like a file name (`script-ep15.md`, `docs/plan.md`) becomes a chip when that file is
    in the channel's folder or its project's; a click shows it in its folder. A workflow that
    works in the channel lists its steps in the panel with where each stands in its latest run
    (Done, Working, waiting, …; nothing for a step not reached).
  - Attaching (the attach-images and attach-preview boards): + picks files, a drop on the box
    adds them, and ⌘V with a picture on the clipboard and no text saves it as
    `pasted-….png` in the temp folder and adds it (`paste_picture`). Pictures the app can draw
    (`is_image`: png, jpg, gif, webp, bmp; not HEIC) show as 88px thumbnails with their name
    and ✕, then a dashed Add tile; other files stay chips. The line under the box says "3
    images · 1 file · drop more or paste ⌘V". A thumbnail opens the preview over the channel
    (and over notes): the name, "1 of 3 · 255 KB · 3024 × 4032" (`image_facts`: the file's
    size and its header's dimensions), Replace (pick a file in its place), Remove, ✕ Esc, the
    picture fit in 760×560 with ‹ › (← →), and the box's pictures to pick from. Sending is
    unchanged: the files are copied into the channel's folder and the post names them. Not
    built, as nothing backs them: upload progress (copying happens on send), a size limit and
    Retry, Edit / Rotate / Crop, and alt text (a post has nowhere to keep it).
  - `task_ids(text)` finds task ids (`ALX-11`) in a post, in order and once each. The channel
    shows a card for each one the company has, under the first post in view that names it
    (a later "depends on ALX-11" shows no second card; `card_owners`). While the task's state
    (its badge) is Working or Monitoring, the card says "Working for 12 min · <what its hooks last said>" with Stop (the same confirm as
    Home's Stop). Once it is in review or done, it says how many files its branch changed and
    what its runs cost (`usage::task_runs`), each left out when unknown, with Diff, which opens
    the task's page on its Files tab: the diff stays in Companies. Nothing records test
    results, so the card never says whether tests pass. The counts are read off the UI thread
    with the posts, again when a task finishes.
- `workflow_chat::edit_step(company, fox, StepEdit)` edits the workflow draft a Direct chat with
  the lead keeps (`direct/{fox}/draft.toml`): rename a step, give it to a bot or to you, remove
  it, or add one (given to you). The next prompt to the lead carries the edited draft.
- `list_dir(path)` lists a folder with directories first. The Files panel uses it.
- `usage` keeps `usage/{yyyy-mm}.jsonl`, one line per session, model and day of the month (UTC,
  like the month; lines written before lines named their day have no `day`).
  `month_report(company, month, sessions)` splits a month into dollars by day, bot (with runs),
  your own sessions, project, model (its `pricing.toml` name) and run (most first, with the
  run's task id, title and outcome from its session and task files), plus tokens, cached tokens
  and the tokens of models `pricing.toml` doesn't price. `months(company)` lists the months with
  a file, newest first; `month_csv(company, month)` writes a month's lines as CSV (quoted, and
  with a leading `'` on a cell a spreadsheet would read as a formula).
- `run_trace::read(transcript, prompts, live)` reads a Claude Code run's transcript (JSONL) into
  what the chat shows of its work, as `Item`s in order: thinking (how long it took: from the
  last input to the line), a command or other call with its result (its last 12 output lines,
  how long, failed when the result says `is_error`), Read/Grep/Glob/LS or Edit/Write calls in a
  row as one row, the latest TodoWrite list as the run's plan, pages it fetched or searched as
  sources, and the context used (the last turn's input over the model's window). Sub-agent
  (`isSidechain`) lines and lines it can't read are left out. `prompts(session_file)` lists the
  permission prompts the session's hooks recorded (`needs_you` "Allow Bash: …?") and when they
  were answered; a call that waited on one says whether it ran (approved by you) or not
  (denied by you: its result says the user didn't want it); one still waiting when the run
  ended is `Ask::Unanswered` (it didn't run, nobody said no). When the run is over (`live`
  false) whatever was still running stopped. A `Bash` call's whole output goes through
  `test_output::parse`. `read_run` takes the run's transcripts and session file; `Cache` reads
  them again only when a file grew.
  `read_codex(rollout, live)` reads a Codex run's rollout (`{"timestamp", "type", "payload"}`
  lines) the same way: reasoning summaries as thinking, `shell` / `shell_command` /
  `exec_command` / local shell calls as commands (exit code and time from their output's
  `metadata`, or its `Exit code:` / `Wall time:` lines), `apply_patch` as one files row,
  `update_plan` as the plan, `token_count` as the context used. Unknown record types are
  skipped; a file where nothing reads as a rollout is None, and the run shows only its status.
  `codex_rollout(codex_home, thread)` finds the file by the thread id Codex's notify reported
  (`sessions/YYYY/MM/DD/rollout-…-{thread}.jsonl`, the session file's `conversation` line);
  the app looks again at most every 10 s while there is none. The format follows Codex's source
  (`codex-rs/protocol`), checked against no real rollout file.
- `test_output::parse(output)` reads a test command's output, narrowly, for `cargo test`, Jest or
  Vitest, and pytest (their own summary line, `test result:` / `Tests:` / `==== … in 0.1s ====`):
  passed and failed counts, each file or module with its tests and what a failed one said, and
  the first failure's error and stack frames (frames in `node_modules`, `node:`, `site-packages`
  are the framework's). Other output is None and shows as the plain command.
- `git` runs the `git` command (no libgit2):
  - `list_worktrees` parses `git worktree list --porcelain`.
  - `status` parses `git status --porcelain=v1 -b` into ahead, behind and a changed-file count.
  - `check_branch_name` runs `git check-ref-format --branch`.
  - `add_fox_worktree`, as above. (`add_worktree`, for a named branch, is kept for scripts.)
  - `work_tree_id` is the tree a task's folder would commit as now, for a reviewed Merge: each
    file's bytes as `git add` stores them (line endings converted by core.autocrlf and `text`/`eol`
    attributes, no filter programs) and its mode as `git add` gives it. Review and commit read the
    same config: on Windows that includes Git for Windows' system config, where core.autocrlf
    usually lives; elsewhere the system config is left out of both.
- `task_state` says where a task stands, from facts Loomfox has (its status, its latest
  session's record, whether the session host still runs it, its own last change, what holds it
  up). Each state has one name (`TaskState::name`): Queued, Working, Monitoring, No update,
  After restart, Needs you, Stopped without reporting, Interrupted, Failed, In review, Done,
  Waiting on, Paused and Idle (plus No agent, for a task in progress that no agent works on).
  No update is two states: `Unverified` (stale evidence while its program may still run,
  counted as running) and `Unheard` (nothing stands behind it: a quiet task with no session,
  or a session whose host hasn't answered past the app's grace, `Liveness::Unreachable`),
  which is neither running nor needs you. No state outlives its session.
  A session that is over and ended before the task last moved status (`activity::status_moves`:
  sent back from review, reopened from Done, moved by hand) no longer speaks for it, so a task
  sent back reads No agent, not Stopped without reporting, and no "stopped" is logged for it.
  `face` gives the words, the colour (`Tone`), whether it needs you and its buttons;
  `row_action` is a task row's one button: Stop while its agent works, Check in once it went
  quiet, else the first of its buttons. `for_task` also turns a task in progress with no
  session and no change for two hours (`QUIET_TASK_AFTER`) into No update (`Unheard`), and reads `Holds`
  (`TaskState::held_by`): a task marked waiting on you (`blocked.by` is you) says Needs you
  (orange, Answer), one whose bot is paused (`paused_reason`) says Paused ("Paused by you",
  "Paused · over budget", Resume), and one waiting on open dependencies or another bot says
  "Waiting on KTS-4" in grey. A session that runs, asks, failed or was cut off speaks first.
  Idle is a bot with nothing on it. Nothing says "blocked". The app draws every state with
  `molecules/task_state.rs` (`state_badge`, `glyph_badge`, `state_line`, `run_outcome`,
  `action_label`) and the shapes, words and colours in `atoms/glyphs.rs` (the task-state
  tokens: amber `#F5B83D` working, orange `#FF9A4B` needs you, red `#F26D6D` failed, blue
  `#8AB4FF` in review, `#FFF5DF` done, grey `#8E8D91` quiet). In Company mode every status
  uses them: Home's rows, bar and tiles, the task page (header, Status, sub-tasks, Related, runs),
  the bot page (header, Tasks, Runs), the project page, channels, discovery, workflows, the org
  chart's strip and panel, Spend and every bot's status (`WorkerState`, `status_label`). A
  task's state comes from `home_work::task_state` (its live session's, else its status's,
  dates' and `holds`), so Home, the task page, the project page, a bot's Tasks tab, channels
  and ⌘K search all show the same badge.
- `Project::code_worktrees(&foxes)` lists the main checkout (`repo/`) first, then the worktrees
  git knows, then folders under `worktrees/` that git doesn't know. Those are flagged
  `WorktreeKind::NotGit`. Each one records its branch, HEAD and whether its folder exists.
- `cleanup` is Settings › Storage's automatic cleanup (`cleanup.toml` in the Loomfox folder).
  The inactive rule's "Then:" menu stores `inactive_then`: `"archive"` (the default, also for
  files written before it) clears a matching worktree like any other rule, the folder going and
  the task and its branch staying; `"list"` only lists it under the rule's matches, so `run`
  (the hourly check and Run now) leaves it and only Clear on the match (`clear_one`) removes it.
  A project's own rules follow the Loomfox-wide choice.
- `waitlist` is the Market waitlist behind Storefront's paywall. `joined(globe)` reads
  `globes/{account}/waitlist.toml` and `remember(globe, sent)` writes it:

  ```toml
  [market]
  joined = "2026-12-11T04:00:00Z"   # when Join was pressed
  sent = true                       # false: kept on this Mac only, no email sent
  ```

  The email is never written to disk. `send(base, email)` posts
  `{"email", "modes": ["market"], "source": "app-storefront", "website": ""}` to
  `{base}/api/waitlist` (the `loomfoxAI/waitlist` service) with `curl`, the body on its stdin.
  `base_url()` is `DEFAULT_URL` (the deployed service the landing site's form posts to) unless
  `LOOMFOX_WAITLIST_URL` is set: then that address, used only when it is `https://` (or `http://`
  to `localhost`, `127.0.0.1` or `[::1]`; any other address makes Join show an error and save
  nothing), and set but empty means nothing is sent. The email box takes Return as Join.

- **Designs** (`design`): `companies/{c}/designs/{design}/design.toml` (name, project,
  created, `created_from`: a channel, a direct message or a task; a random `uid`),
  `pages/{page}/page.toml` (name, order) and one folder per version, `original`, `a`, `b`…
  (`version.toml`: title, author as a bot, a person, imported or unknown; state drawing, ready
  or failed; created; note), each with `index.html` and `assets/`. New design, page and letter
  folders are made with one `create_dir`, so two bots never get the same letter.
  `save_version` cleans first, copies the assets (regular images and fonts only, within
  limits), writes the HTML, then marks the version ready, each file written whole; a new
  version that fails is removed, and saving over a version lists the layer ids it lost.
  `design::html` cleans with html5ever (`dom_query`): allowed elements and attributes only, no
  scripts, handlers, frames, `<base>`, `<link>` or refreshing `<meta>`; `src`, `href`,
  `srcset` and CSS `url()`/`image-set()` only to `#fragments`, `assets/…` or raster `data:`
  images; `@import` and `@namespace` become `/**/`. CSS is read as tokens with `cssparser`
  (line ends and NUL normalised first) and only the bad ranges cut, again until nothing
  changes; a `<` that could start a tag is written apart, and a sheet that still could, nests
  too deep or doesn't settle is dropped. A `<style>` keeps only its own text. C0 control
  characters other than tab, LF and CR go, and every `<meta charset>` is replaced by one
  `<meta charset="utf-8">` first in `<head>`: a viewer must serve versions as UTF-8. Every
  design, pages, page and version folder must be a plain folder (no link) directly inside its
  parent, checked when read and again before each write. `prepare` also gives every layer
  (body elements but `br`, `style` and the inside of an `svg`) a `data-lf-id`: kept when well
  formed and first, else `l` and a hash of its place, so the same document gets the same ids.
  `read_html` cleans again on every read; `layers` lists id, tag, text and parent layer.
  Comments (on a layer or a point, with replies and resolved), the picked version per page and
  built pages are `design::records`: one JSON file per design in the state folder
  (`designs/{hash of the company path}/{design}-{uid}.json`), written only by a vouching
  process under `RecordLock`. A pick needs a ready version and keeps a digest of its cleaned
  HTML and assets (`content_digest`, none when the assets hold a link, anything but files
  and folders, or folders too deep): changed since, it is no longer current; a picked
  version can't be saved over or marked again. The design's status (Exploring, Picked while a
  pick is current, Built) comes from them. Version authors are shown marked unverified.
  Asks to draw are kept there too (`records::ask`, `records::sent`): the bot, your words, the
  pages with the versions each had before, how many versions, and how it was sent (a run and
  the DM message's key, held for your OK, or why it failed). `design::asking::state` works out
  what came of one each time it is read, never writing: done once every version asked for came
  (saved, or failed with a reason); drawing while its run is going and the turn on its message
  hasn't ended; stopped when the run or that turn ended short, or after 15 minutes with no new
  version; held while the bot's folder waits for your OK (stopped once set aside); not started
  with why. `design::transfer` exports a version as one HTML file, cleaned again, with each
  `assets/` file it uses (regular files reached through plain folders only, images and fonts,
  within the asset limits) inline as a `data:` address, and a design as a stored zip of those
  files at `{design}/{page}/{version}.html`, named by ids only. Import saves through
  `save_version` (so it is cleaned like any draft, author `imported`, titled by the file name)
  after writing its `data:` images and fonts out as `assets/import-N.ext` (a base64 address's
  `#fragment` kept), so an export comes back whole; its HTML may then be at most 5 MB, as for
  `save`, and `missing_assets` lists `assets/` files it names but lacks; an image file becomes
  a version showing it (checked by its first bytes) and an SVG is cleaned inline.
  `design::ask_message` is what the bot gets: your words, then the design and page ids, the count, `loomfox design draw/save` and, for an untitled design, `rename`.

### Session records (loomfox-agents)

Every tab Loomfox opens in a project (your shell or a fox's folder) writes
`projects/{project}/sessions/{YYYY-MM-DD-HHMMSS}-{6 hex}.jsonl`. This includes plain shell tabs,
whose `agent` is `"shell"`. Each file holds one JSON object per line, is append-only, and uses
UTC times:

```
{"ts":"2026-12-03T14:05:09Z","event":"start","session":"2026-12-03-140509-3fa2c1","agent":"claude","fox":"ren","company":"Kitsune Studio","project":"booking","worktree":"/…/worktrees/ren-fix-auth","task":null,"cmd":"claude --settings '…'"}
{"ts":"2026-12-03T14:05:12Z","event":"status","status":"working","detail":"UserPromptSubmit"}
{"ts":"2026-12-03T14:06:40Z","event":"status","status":"needs_you","detail":"Claude needs your permission to use Bash"}
{"ts":"2026-12-03T14:09:02Z","event":"exit","code":0}
```

- `status` is one of `working`, `needs_you`, `failed`, `ready` or `idle`, and `detail` is
  optional. `failed` comes from Claude Code's `StopFailure` (a turn that ended on an error).
- `code` is `null` when a signal ended the process, or when the tab was closed while the process
  ran. `how` says how it ended when Loomfox knows: `exited`, `closed` (by you: a tab closed, a
  task discarded, a workflow stopped), `host_lost` (the host died, the computer restarted, or
  Loomfox quit with the program in it), `folder_gone`, `spawn_failed`.
- Closing a tab writes one record: the exit line with
  `"how":"closed"` (through `run_end`, which also ends its dispatch as closed by you). A session
  that had already ended gets a second exit line saying `closed`, with the first one's code;
  the last exit line is the one read. `{"event":"closed"}`, from older files, reads the same
  (`usage::Session::closed`). A session that ended in any way (closed, exited, failed, lost
  with the host, its folder gone) is unlinked from its task (`task_state::linked`; a program
  the host says is gone counts as ended before its exit line is written): it no longer speaks
  for the task, the task's status (To do, Doing, Review, Done) never changes because of it, and
  the task's Runs list leaves it out (its cost still counts). Its history keeps it, as "Ended".
  A program that had failed keeps "Failed (exit N)".
- Dead sessions close themselves. Each reconcile pass (startup, a host change, the 15s tick;
  `data::reconcile`) ends the runs whose program is gone (`run_end::reconcile_root`) and then
  every other session file with no exit line whose program the host says is gone
  (`end_dead_sessions`: "host lost", or "folder gone"), past the launch grace. Nothing in such a
  session can be acted on, so Needs you never lists it and has no Dismiss: the activity log
  gets at most one informational line ("… was interrupted", "… failed", "… stopped without
  reporting"; `HomeView::ended`, `note_states`). Its sidebar row follows its tab: a tab still
  open keeps the row with its final state (Failed: exit N, Interrupted, Done) until it closes;
  with no tab there is no row. That holds across a restart even once the row's folder is gone
  (its task merged): `restore_saved` (`recovery::saved_in`) brings each tab you hadn't closed
  back as it ended, never waiting to resume, since nothing starts in a missing folder. Only a
  folder no company lists any more (its project removed) brings nothing back.
- A task is formed from any number of sessions, by any bots and you. Each session has its own
  state (`task_state::for_session`, `data::SessionView`): Working, Monitoring, Needs you, Idle,
  No update, After restart, Interrupted, Stopped without reporting, Failed, Paused and Done. A
  worker run (`task_state::worker_run`: a bot's session on a task) and a plain session (yours, or
  a bot's with no task) differ only in how a turn ends:

  | Signal | Plain session | Worker run |
  |---|---|---|
  | `SessionStart` (idle) | Idle | Idle |
  | prompt, tool (working) | Working | Working |
  | Notification, permission, a question (needs_you) | Needs you | Needs you |
  | `Stop` (ready), program alive | Done | Idle (waits for its next message) |
  | `Stop` with background jobs open | Monitoring | Monitoring |
  | `StopFailure` (failed) | Failed | Failed |
  | `loomfox done` | n/a | Done |
  | program exits 0, or after its turn | Done | Stopped without reporting |
  | program exits non-zero | Failed: exit N | Failed: exit N |
  | host lost mid-turn | Interrupted | Interrupted |
  | alive, mid-turn, nothing for 30 min | No update | No update |

  "Stopped without reporting" is only ever a worker run whose program ended without
  `loomfox done`. A task's badge leaves out a session that is Idle or Done at its prompt (it
  shows the task's own status). A task's own status is Companies
  mode's; a session's state never carries it. While the task is To do or Doing, its badge (Home,
  board, bot page, org) rolls up all its linked sessions, those that haven't ended: the one that
  most needs saying speaks (`task_state::urgency`: Needs you, then what runs, then the rest; the
  latest among equals). With none linked (its only session died, say) it shows its plain status
  (To do, Doing, Review, Done).
- The app writes `start`. `exit` is written once, by `loomfox_core::run_end`, which also ends
  the session's dispatch. Agents append `status` lines through hook mode.

#### Reloads only read

`data::load` (every reload, about every 5 s, and on file changes) writes nothing under the
globe; a test snapshots every file and folder around two loads. What used to be finished on a
reload happens where it is caused:
- `data::migrate`, once when the app starts, over every globe: untouched old "discovery"
  projects go to the Trash, a company from before Channels gets its goal's channel
  (`channel::ensure_first`), tasks from before short ids get one (`task::backfill_ids`).
  Running it again changes nothing.
- The asked / stopped / interrupted / failed lines of the activity log are written by the
  reconciliation pass (`data::note_states`, from `Shell::settle_runs`), once per change, so they
  can land up to one settle period (15 s) after the session said it.
- "Passed N% of budget" is written when new usage is recorded (`usage::Scanner::update` wrote a
  month file), and on the first scan after start; `scan_usage` writes month files only when new
  usage arrives.
- Git reads run with `GIT_OPTIONAL_LOCKS=0`, so `git status` never refreshes a repository's
  index file.

#### The end of a run (`run_end`)

Three records say a session is over: the exit line, the session host's `exited`, and its
dispatch's `ended` in `runs/{n}.toml`. `run_end::end_session` writes them together: the exit
line if missing, then `ended` and `ended_how` (`done` for `loomfox done`, else the exit line's
`how`), hands the mail waiting in `dispatch-{n}/new` to another live run of the worker or to
the worker's box (its next run gets it; mail sent to `dispatch:N` after it ended, and answers
to what it asked, go the same way), and runs `workflow_run::reconcile`, which fails (or,
for `closed`, stops) the step at once; only `done` keeps the minute's grace. It is idempotent: a
run already ended keeps its end. Callers: the host when a program exits or is killed
(`closed` when an app killed it; once per session, and always before the session stops being
listed as running, since one neither listed nor ended reads as lost with its host and would be
resumed: `server::record_end`), the app when a tab closes, when a tab's own program exits or
the app quits, when the host it ran in went away, and when a launch fails; `loomfox done`;
and `run_end::reconcile`, which ends a run whose session file has an exit line, whose session
file is gone, or (given the host's live list) whose program isn't running, after a 30 s launch
grace (`SPAWN_GRACE`: the record is written before the spawn). A starting host runs it over
`LOOMFOX_ROOT` (or `~/loomfox`) with an empty list: after a crash or a reboot every run still
marked going is `host_lost`. The app runs it at start, when the host's list changes, when it
connects to a new host, and every 15 s; `loomfox dispatch list` runs it too.

Each run records what runs its program (`Run.owner`, `run_end::claim`, written just before the
program starts): the session host (its folder and pid) or an app in its own terminal (its pid).
A list speaks only for its own: the host's for runs it owns (by folder, canonically), the app's
for its own terminals. A run owned by another host or app (a second `LOOMFOX_HOST_DIR` on the
same folder, an app running agents itself while a host starts) is ended `host_lost` only once
that owner's pid is gone, with or without a host to ask. A run no one claimed (from before
owners) is judged by any list, as before.

Liveness is one rule (`data::liveness`): the app's own terminals (`app_session_started`) and the
host's latest list, as a `run_end::LiveSet` (paths compared canonically, so a root reached
through a symlink is one root). With no answer from the host it is Unknown for 15 s
(`UNKNOWN_GRACE`), then Unreachable. The host connection is a `client::Link`: when the host goes
away, the next tick connects again (starting a host), backing off from 2 s to a minute; host
sessions are keyed by host pid and id, so a new host's sessions are picked up. Every session the
host lists goes through `settle::settle` on each tick: an exited one is recorded and forgotten
in the host (not restored as a tab), a running one whose folder is gone is ended `folder_gone`
(not `closed`: its file keeps its last state, and its row comes back as it ended) and killed
(the host keeps that word, and its open tab reads `folder_gone` too, never the kill's exit 129),
tab or not; a tab set dropped because its folder went ends its tabs the same way. A
tab whose connection ended ends its run `host_lost` only if that host no longer answers (or
another took its place); the same host still answering shows it again. The Code sidebar's chips
take their shape from the session's task state where Home lists it.
- Each line is a single append write.

The tab's shell gets `LOOMFOX_SESSION` (the file), `LOOMFOX_COMPANY`, `LOOMFOX_PROJECT` and
`LOOMFOX_FOX`.

**Agent wrappers.** Every tab the host spawns with a session file has Loomfox's `claude` and
`codex` wrappers first on its PATH (`loomfox_host::shims`, written to `shims/` in the state
folder, `LOOMFOX_STATE_DIR` in tests). Each is `exec <loomfox> shim claude "$@"`: `shim` finds the
real program further down PATH (`which-real`, never a wrapper) and runs it with the same hooks
Loomfox adds itself (`hook-settings`: Claude Code's `--settings`, merged with any JSON
`--settings` given; Codex's `-c notify=…`), pointed at `LOOMFOX_SESSION`. So an agent typed by
hand into a plain shell tab reports like one Loomfox started, and that shell's session shows the
agent's state. With no session, or when Loomfox already hooked it (`LOOMFOX_HOOKED` names the
session file: Loomfox's own launches through the login shell meet the wrapper too), the real
program runs unchanged. A zsh tab gets a `ZDOTDIR` whose files source the user's own (from
`LOOMFOX_USER_ZDOTDIR`, else `$HOME`) and then put the wrappers first again, since a user's
`.zshrc` usually puts its own folders first; after `.zlogin` the user's `ZDOTDIR` is back. Run by
an absolute path or an alias, an agent skips the wrapper and reports nothing.

The trust prompt (Claude Code's or Codex's, seen on the screen before any hook can speak) is
Needs you until the first hook line or the first key typed in that tab (the host writes `idle`,
"trust answered").

**Hook mode.** The app binary doubles as the hook command:

```
loomfox hook --session <file> --claude <HookEvent>    # Claude Code's hook JSON on stdin
loomfox hook --session <file> --codex <payload-json>  # Codex's notify argument
loomfox hook --session <file> --status needs_you [--detail <text>]
```

- **Claude Code** starts as `claude --settings '<json>'`. The JSON is inline and per session, and
  registers one command hook per event. The user's `~/.claude` settings are not touched; Claude
  Code merges these hooks with theirs. The events map to statuses like this:

  | Claude Code event | Status |
  |---|---|
  | `SessionStart` | idle |
  | `UserPromptSubmit`, `PreToolUse`, `PostToolUse` | working |
  | `Notification`, `PermissionRequest` | needs_you (Claude's `message` becomes the detail) |
  | `Stop` | ready |
  | `StopFailure` | failed |
  | `SessionEnd` | idle (back at a tab's shell, or the conversation cleared) |

  `PostToolUse` is not in the original mapping. It moves a tab off "needs you" once you answer a
  permission prompt and the tool runs. The `PermissionRequest` hook prints nothing, so Claude
  Code still asks you; Loomfox never answers it.
- **A bot's command requests** (`hook::bridge_permission`, `approval::command`): in a bot's run
  the `PermissionRequest` hook files the call to Needs you and waits for Allow once (⌘↵),
  Always allow (A) or Deny (D). Always allow (`approval::command_rules`) keeps a rule for that
  bot, its company, the canonical folder it ran in and that exact command text (spaces at the
  ends trimmed, nothing else) in Loomfox's state folder (`command-rules.json`), never in Claude
  Code's `--settings`. It is offered only when the Bash input holds nothing but `command`,
  `description` and `timeout` (`dangerouslyDisableSandbox` only as false; any other field is
  shown on the request), the command uses an allowlist of characters (no quotes, `$`, `;`, `&`,
  `|`, redirects, globs or line breaks), its program is on `command_rules::PROGRAMS`, named
  exactly (date, uname, pwd, whoami, id, echo, ls, du, df, stat; not git, whose repository config
  can run programs, and nothing that reads a file, since a path can be a link out of the folder),
  and it names no path (flags only; no `/` or `..`; no flag that follows links),
  run in the folder Loomfox launched the run in, for a run whose bot Loomfox recorded at launch
  (`dispatch::record_launch_bot`, not the run record in the company folder). The hook answers a
  covered call, in exactly the rule's folder, without filing it. Rules are listed in Settings ›
  Access with Remove; firing a bot drops its rules (`fire::revoke_all`) and Undo doesn't bring
  them back (Undo drops any rule for the bot first and refuses if one is left). Every change to
  `command-rules.json` (an Always allow answer and its take-back, Remove, a firing) takes its lock, reads the file
  and changes what it says now (`command_rules::edit`), so two companies' answers at once both
  keep their rule; one that can't get the lock saves nothing and says so. It is a last lock
  (`RecordLock::take_last`, `locks/command-rules.lock`, never one a record shares): the answer
  adds its rule while it holds the approval's lock, and nothing is locked under it. A request's hash
  covers every input field besides the description, so a call that changed isn't the one you
  pressed for; one with any field besides `timeout` opens on its own page before it can be
  answered. The bot's page has no list of them yet.
  While a request waits, the bot's session
  says `Waiting for your OK to run …` (`command::waiting_detail`), never a question: Needs you,
  the bell and the toast list only the request, the task banner and the DM or channel line say
  it waits for your OK with Open in Needs you, and a reply doesn't unblock it. Once a request is
  answered, timed out or let go its record goes; a display copy (`command-shown`, no hash) keeps
  its page showing the command, who and where, and never allows anything. A request filed to a
  channel shows there as the bot's card with the same buttons as its Needs you row (Details and
  Allow once beside the whole call, wrapped, never cut; Review alone for a call to read on its
  page first, `chat_cards::card_command`, checked again on the press by `allow_from_card`), and a refusal
  shows under the stream (`co.error`), so Allow never seems to do nothing.
  From the command line, `approval show N` and `list` treat an item as a command request
  whenever Loomfox holds a record for it, whatever kind the company folder says, and print it
  only from that record (`command::shown`): the bot's name, the tool, every line of the call
  (split on line feeds only; what doesn't print escaped with `visible::escaped`, and line
  breaks escaped in one-line fields), a warning line before a folder that isn't the run's own,
  and the input's other fields. Each record holds a random `code` (`CommandRecord::code`) that
  only `show` prints, never in an agent's session; `approval approve N --code C` is Allow once
  through `approval::answer_command`, as the app does, and is refused without the code or with
  another one (the call's hash, which the agent can compute, doesn't do). `decline N` is Deny.
  `--all-folders` and `--everyone` are refused for it. It never goes the folder-request way
  (which once ended the asking session and let the request time out as declined after "You
  allowed").
- **Codex** starts as `codex -c 'notify=["<loomfox>","hook","--session","<file>","--codex"]'`.
  Codex runs that program with one JSON argument. Its only event, `agent-turn-complete`, maps to
  ready. Otherwise a running Codex tab shows working.
- **Trust prompts**: Codex gets `-c projects={ "<dir>" = { trust_level = "trusted" } }` (one inline table: Codex splits `-c` keys on every dot, so a quoted path key fails) only when the project's own repository is trusted (`git::trusted` on that repository: made with `--init`, or trusted by the user with `project trust` / `--trust-hooks`, which agents can't run) and the folder is that repository or one of its own worktrees directly under `work/` (its `--git-common-dir` is the repository's `.git` and the repository lists it), compared as canonical paths (`worker::codex_trust_args`; nothing is written to `~/.codex`). Clones and added folders not trusted, and every other folder, show the trust prompt as Needs you; Loomfox never answers it. Claude Code gets no such flag: its prompt is always Needs you.

**What a tab shows**: `TerminalView::status`, built on `SessionStatus::effective`.
1. The process exit wins: exit 0 is ready, and any other exit (or a signal) is failed.
2. While the process runs, the agent's latest hook status counts (`failed` included).
3. Without one, what the program reports itself (OSC 7501, see loomfox-term) counts.
4. Without either, a shell is idle (a dim dot) and an agent is working.

**An agent typed into a shell** (no hooks; `loomfox_agents::front`): every 1.5s the app looks
for an agent in front of each shell, and the tab then shows that agent's status, from the
strongest signal it has:
1. its OSC 7501 report (working, blocked = needs you, done = ready, error = failed);
2. a choice on its screen (needs you);
3. its title's leading glyph (`front::title_status`: Claude Code's ✳ at rest, a braille or
   quarter-circle spinner working; Gemini's ✦ ⏲ ◇ ✋);
4. output in the last 2.5s (working).

A turn that was working and then rests shows ready (done), not idle. When the agent leaves the
foreground, the tab keeps how it ended until the next agent starts: failed when it reported
`error` or its exit code was non-zero, else ready (or idle if it never worked). The exit code is
known only when the shell sends OSC 133 D (shell integration); Loomfox adds none.
A status change sends `StatusChanged`.

A row's dot and the footer's "Needs a look" use the row's most urgent tab; failed counts there
as needing a look. Tabs read
their session file every 400ms, reading only complete new lines.

Unit tests build a tempdir fixture of a small `~/loomfox`.

### loomfox-term

`Terminal::spawn(SpawnSpec { program, args, cwd, env, title }, GridSize)` starts a program in a
PTY. It uses `alacritty_terminal` (Apache-2.0) for the PTY, the parser and the screen. None of
its code comes from Zed's GPL `terminal` or `terminal_view` crates. The handle offers:

- `write`, and `paste`, which uses bracketed paste when the program asks for it. Pasted text
  goes through `sanitize_paste` first (control characters, ESC and 8-bit CSI among them, are
  dropped but tabs and line breaks), so it can't end the paste early; an answer typed in from
  the task page uses the same rule.
- `resize(GridSize)` and `scroll(lines)` through the scrollback (10,000 lines).
- `snapshot()`: the visible cells (char, fg, bg, bold, italic, underline, strikeout,
  wide-character halves), the cursor's position and shape, and app-cursor mode.
- `events()`, an async channel of `Wakeup`, `Title` (OSC 0/2), `Bell` (not for replayed
  output), `ProgramStatus`, `CommandFinished(code)` (OSC 133 D) and `Exited(code)`. `apply`
  records titles, program statuses and exits from it; `program_status()` reads the last one.
- **Program Status Protocol (OSC 7501)**, in `program_status`: a terminal fed through a
  `Feed` (`Terminal::remote`, every session-host tab) answers the `OSC 7501 ; ?` query at its
  place in the output, so the answer goes before the device-attributes answer after it (the
  program takes the protocol as supported only then). Replayed output is never answered, but its
  reports still set the status. Only the root record counts; OSC 133 A ends the program (keeping
  a `done` or `error`), RIS and a root `state=clear` forget it. Grammar and limits follow
  Orca's reader. Claude Code (2.1.295 and later) reports this way and then drops its title
  glyphs.
- `title()`, which picks the spawn title, else the program's title, else the program name.
  `exit()` returns the exit code; `kill()` stops the program.

Pure helpers, with unit tests:

- `key_to_bytes`: xterm sequences for printable keys, Enter, Backspace, Tab, Shift+Tab, Esc, the
  arrows (and their application-cursor form), Home and End, PgUp and PgDn, Insert and Delete,
  F1 to F12, Ctrl+letter and Ctrl+symbol, Alt as an ESC prefix, and modifier parameters.
  Command keys map to nothing and stay with the app.
- `Palette`: resolves the 16 ANSI colors, the 256-color table and truecolor. The Loomfox palette
  uses brand colors: fox orange is yellow, apricot is bright yellow, the brand green is green,
  and the default text is chalk on night.

Integration tests run `/bin/sh` and check:

- output reaches the grid;
- exit codes 0 and 3 are observed;
- OSC titles are read;
- typed input reaches the program;
- SGR colors are parsed;
- resizing changes the grid size;
- a missing program doesn't panic.

## The window

- **Top bar**: a centered hyuskui `Tabs` switcher for Companies | Code | Market. Companies and
  Market show a placeholder page.
- **Rail** (64px): the globe switcher at the top, a divider, then one avatar per company of the
  active globe, with a tooltip and a `+` button. With no globes at all, the window says where it
  looked; an empty globe shows the rail beside its light at 88px, "{globe} is empty", a line saying a new
  globe brings nothing from the others, and Start a company / Open a code project
  (`empty-start-company`, `empty-open-project`). At launch it selects
  the first company that has a code project. Under the switcher, a search button (⌥⌘F, View ›
  Find Company…) opens a 360px popover that lists every company of the globe with its tile, the
  current one lit, and a count line ("8 companies", "2 of 8 companies"); typing filters them by
  name (any case). Each row's second line is the mode's count ("5 bots · 1 working" in
  Companies, code projects and agents in Code). ↑/↓ move, ↵ or a click opens one, Esc closes. The company tiles scroll when they don't fit; the
  search button and `+` stay put. See "Globes" below.
- **Search inside a company** (⌘K in Companies mode; in Code, ⌘K still opens the + menu and its
  search): an 880px panel over the window, scoped to the company shown (its name is a chip in
  the field). `loomfox_core::find::find` reads the company's tasks (title, short id, description,
  labels), bots (name, id, role), messages (channel posts and task chats) and task reports
  (`tasks/{stem}.report.md`, by name or text), off the UI thread on each change, nothing indexed.
  Each kind is ranked (title starts with the query, a word in it does, the title contains it,
  only the rest does), then newest first, 30 at most. Pages (the company's own, its channels and
  its visible projects) match by name at once; an empty query lists them. Filters: All, Tasks,
  Bots, Messages, Files, Pages, with counts (Tab / ⇧Tab cycle them). Rows are grouped, the
  query is marked in orange. States follow the Task states design, as on every other screen: a
  task shows its state badge (as on Home and the task page), a bot its session's shape and
  word. The selected row's preview on
  the right has the badge, then the line under it (the state's shape and `TaskState::face`
  words in its colour, "Interrupted 5m ago"), its details and Open task / Open bot / Open channel and Reply (the task's reply box,
  the channel, or a bot's conversation as Message). Both stay in Companies; there is no Open
  in Code (the top nav switches modes). ↑/↓ move, ↵ opens, Esc or
  a click outside closes. When nothing matches: "Nothing in {company} matches", Give someone a
  task (Home with the query in its composer, to pick who gets it and send; also ↵), who it
  would go to and in which project, and Go to Needs you, Home, Bots. A Give someone a task row
  also ends every non-empty result list.
- **Left panel** (`organisms/code_sidebar.rs`, the canvas Code page's worktrees board):
  - **Header**: "Projects ⌄" opens the view menu (Collapse all projects, Show hidden
    projects); the bell opens Activity (its badge
    counts what needs you); the folder-plus opens Add project: Clone from GitHub…, Open a folder…
    (⇧⌘O), New empty project… (⇧⌘N), New group.
  - **New empty project** (`organisms/project_forms.rs`): a name only (bots build the rest); it
    joins the group its menu was opened from, else none. Create makes an empty git repository.
  - **New group**: a form over the bottom of the panel, named inline, with every project (those in
    no group first) to tick and move in. Ticking none makes an empty group, which stays and shows
    "Add a project" under its heading.
  - **Company row**: its tile, name and "N projects".
  - **Groups** (`CompanyUi::groups` in `ui.json`): a heading with its count and, folded, the
    roll-up of its projects' states; a click folds it, a double-click renames it. Its ⋯: Rename,
    Add a project… (New empty project, joining the group), Collapse all, Ungroup. A group stays when
    its last project leaves; only Ungroup removes it. Projects outside any group follow the
    groups.
  - **Project rows**: chevron, tile, name and, closed, the roll-up of its sessions' states
    (needs you first, quiet last; `roll_up`). On hover: ⋯ (Project settings, Change icon, Move to
    group › each group / No group / New group…, Hide from sidebar or Show in sidebar, Remove
    project…) and + (New worktree). Right-click opens the same menu. Dragging a project onto
    another puts it in that place and that project's group.
  - **Open project**: You (your checkout's branch; a detached HEAD reads "detached at {sha}"),
    then one row per open session (`session_rows`): every terminal tab in one of the project's
    folders, an agent's or a plain terminal's, in the order they opened. A row shows who runs it
    (your face, or the bot's face and name), the agent's mark and name (or "Terminal"), and its
    own state's shape and words ("Needs you: Allow Bash?", "Failed: exit 2") with the branch
    it runs on, quiet, in mono. A session running in your checkout hangs under the You row
    (`nest_items`), on the same left rule, and drops what that row already says: no "You", no
    branch ("✳ Claude Code / — Idle"); a bot's keeps its face and name. A session in a worktree
    has no folder row and stays a row of its own with its branch. Under a Claude Code session
    hang its subagents, one level further down: each `Agent` (formerly `Task`) call in its
    transcript (`jobs::Scan::subagents`), running until its result (a background one: its task
    notification), then done or failed; every running one shows and the last three finished.
    They are read-only and a click brings the session's tab up. Other agents write no such
    signal, so their sessions show none. Clicking a session row brings its tab up. A row lasts exactly as long as its
    tab: closing it takes the row away and deletes nothing (folder, branch and task stay). Code
    mode shows no tasks: no task titles, task states or task menus here; a task's sessions are
    listed on its page in Companies. "+ New worktree" ends the list.
  - **Clone from GitHub** (`organisms/clone_github.rs`, lists from `loomfox_core::github` via
    `gh`): the GitHub org picker (starting on the org the company's projects come from, else your
    first organization), a search over its repositories (names starting with the query first),
    `org/repo` to search every account gh can see (the typed org's matches first, then the same
    name elsewhere, and "Missing an org? Grant Loomfox access on GitHub"), or a pasted URL, "In Loomfox" on repositories the company
    has already (by `origin`), the group it joins, the folder and branch. Clone runs the New
    project clone; while it runs, the project's row shows in its group with git's phase and a
    progress bar (`clone_progress`).
  - **Not connected** (`organisms/github_connect.rs`, `github::check`): with no gh, Install with
    Homebrew (`brew install gh`, when brew is there) and cli.github.com; with gh signed out,
    Connect GitHub runs `gh auth login --web -h github.com --git-protocol https`, shows its
    one-time code with Copy code, opens the device page, waits ("Waiting for GitHub…"), and lists
    the repositories once it exits 0 (Cancel kills it); with gh signed in but not yet used here,
    "Found a GitHub sign-in on this Mac (gh · login)" with Use it. Use it (or connecting) writes
    `github = "gh"` to the globe's `globe.toml`; without it nothing is listed. A public URL clones
    with plain git either way; a private GitHub URL says "This repo is private. Connect GitHub to
    clone it." Screenshot checks stub gh with `LOOMFOX_GH`.
  - **Activity** (the bell): a filter box (project or bot), project chips, state chips (All,
    then each state with its count), and a card per thread with its state glyph, title, age, the
    agent's line, bot face and "project · branch". A card that needs you shows only its state and
    title: a click opens its terminal, where the agent's question is answered (nothing is typed
    from a card). Failed cards have Open terminal, finished ones Review. Mark all read / Clear done close the list.
- **Create worktree** (a project's + or "+ New worktree"), one 540px dialog over a dimmed window, × and Esc close it:
  - Bot: You, then the company's bots that can take work. It starts on the bot whose + opened
    it, else You; the branch follows it (`{bot}/{task}`).
  - Project (its folder+ opens the Add project menu) and Run on (Local Mac, the only place).
  - Create From (optional), with the base branch pill on its right, and four tabs: sparkle (a new
    branch from a name; `#1234`, a PR/issue URL or an existing branch typed here are recognised),
    GitHub (a pull request or issue read with `gh pr|issue view`; a pull request starts from its
    branch; disabled with a tooltip until gh is connected), branch (on top of an existing branch)
    and Aa (the branch named exactly as typed). An empty name takes a random two-word one.
  - Agent (optional): agents found on this Mac, Claude Code first; Blank terminal for You.
  - The branch is `{bot}/{name}`, with -2, -3… when that one exists (Aa: exactly as typed).
  - The footer is Create ⌘↵ alone; ⌘↵ creates from any field.

  Rows are read again:
  - off the UI thread every 5 seconds,
  - when the window comes to the front,
  - when a tab's process exits,
  - after a bot gets a folder.

  The first two redraw only if what was read (companies, git status, file letters, globes)
  differs from what is shown, or the window has gone 30 seconds undrawn, so "3m ago" moves on.
  The others always redraw. A text field blinks its caret only while it has focus and the
  window is active.
- **New fox** opens a dialog with these fields:
  - name (checked as in loomfox-core), role, reports to (you or a fox), and model (optional);
  - skills: a checklist of the company's and globe's skills, each marked with its level. The
    company's skill wins when both levels have the same name. With none, it says "No skills yet
    in your globe or company";
  - first memory (optional, multi-line);
  - "Add to {project}" (on by default, for the selected project).

  Create makes the project folder first, so a git failure leaves no fox behind. It then writes
  the fox, reloads, and selects the fox in the project with a shell open. The footer's "All N
  foxes" follows. Errors show in the dialog.
- **Main**: the worktree header, then the tab bar. The header shows:
  - the bot's face (yours for You; it opens the bot's profile inside Code), the branch checked
    out there (else the folder's name), and a line with the project and the tab count. Code
    mode shows no task: no title, number or status;
  - **Review changes +N −M** (toggles Review changes in the centre, `toggle_review`; lit while
    on; the counts are `diff_totals`; only for a worktree with git) and **Bot profile ›** (tooltip: "N skills · M memories"), both 36px pills.
  - when the row's own folder isn't there, a note (`folder_note`): "Merged into {base} · {commit}"
    for a merged task, nothing for a task not started, else "folder missing", with where its open
    tabs run ("running in the project folder") while any are open.

  The tab strip's ⋯ menu ends with the branch's actions (`branch_menu_items`): its pull request
  (or Open pull request), Merge {branch} into {base}…, Copy branch, and Discard branch and
  folder…; the Merge and Discard dialogs name the branch too. They run on the task machinery
  and update the linked task as before (a merge makes it Done). Move to, Start and Archive are
  Companies mode's. The strip is 42px; the selected tab
  takes the page colour with a 2px fox-orange line under it. A tab's title is the
  conversation's (the agent's OSC title or prompt), falling back to the task's title.
  Each tab is a **live terminal**:
  - **Tab contents**: a status icon, a shell or agent mark, the title and ×. The title is the program's OSC title, else the program name.
  - **Status** is the session's own state (see "Session records"), drawn with the same
    task-state glyph as its left panel row: an agent's from its session file, a terminal's from
    its program; once the program exits with its tab open, Done (exit 0), Failed (exit N) or
    Interrupted (a signal). Tabs that aren't terminals keep their plain status dot. On needs you, the header shows the agent's message.
  - **× kills the process** and closes the tab.
  - **`+`** opens the new-tab menu (see "The + menu" below). Agents start through `$SHELL -lc`,
    so they are found on the user's PATH even when the app was opened from Finder. If one is
    missing, the tab prints a one-line message and exits with code 127.
  - **Every row has its own tabs.** A row gets a shell tab the first time you open it. Tab sets
    are keyed by folder, so they survive reloads. Switching rows switches the tab set; the
    processes keep running.
  - **Terminal behavior**: clicking focuses it and keys go to the process. Cmd+V pastes, and
    Cmd+C copies a selection (selection itself is not wired yet); other Cmd shortcuts stay with
    the app. The wheel scrolls the scrollback, the PTY resizes with the panel, and redraws are
    throttled to about 120 a second.
  - **Mouse in programs**: when a program turns on xterm mouse tracking (DECSET 1000, 1002 or
    1003, as Claude Code does), clicks, releases, drags and the wheel are sent to it as SGR
    (1006) or legacy reports instead. That is what makes Claude Code's choices clickable.
    Shift-click and shift-wheel stay with Loomfox. The encoder is
    `loomfox-term/src/mouse.rs`.
  - **Drawing**: cell backgrounds are quads. Text is painted in shaped runs per style, and each
    run starts at its own column. Characters outside ASCII (wide CJK, emoji, box drawing) are
    painted one at a time, so they can't push a row out of line. Cursors are a block, beam or
    underline, with a hollow block when the tab is unfocused and no cursor after the process
    exits.
- **Right panel** (300px, `organisms/right_panel.rs`): icon tabs (Files, Agents, Source control,
  Checks), the chosen one underlined in fox orange.
  - **Files**: the real company folder tree, names in mono and folders ending in `/`; folders open
    and close on click, and clicking a file opens it in a tab (see Tab kinds). Names / Contents
    switch between finding by name and by content. `repo/` and the folders in `worktrees/` are
    not expanded.
  - **Agents**: the company's live sessions (from their session files), those that need you first,
    then those running: agent · bot, its state glyph, its branch and task, what it last said,
    and Answer / Open (both bring its tab to the front).
  - **Source control**: the selected worktree's branch and how many commits it is ahead of its
    base, a commit message (empty commits as the task's title), **Commit** (`git add -A` and
    commit, in the background) and **Ask {bot} to commit** (a message in the task's chat), the
    uncommitted files with their letters (each opens a diff tab at that file), and **Open pull
    request** / **Merge** (the task's own flows). The header's +/− is the whole diff against the
    base, new files included (`review::totals`), the same figure as Review changes.
  - **Checks**: the commands under `[checks]` in the project's `project.toml` (`tests`, `types`,
    `lint` first, then the rest by name), run in the worktree through `sh -c` (`core::checks`).
    A check passes on exit 0 and shows its last line. They run by themselves, when the worktree's
    diff changes, only in a trusted repository; otherwise only on **Run checks**.
- **Review changes** (`organisms/review_changes.rs`, `organisms/diff_view.rs`): the worktree's diff
  against its base, read by `core::review` into files, hunks and numbered lines; a run of added
  and removed lines is one change. The diff tab (`Form.tsx · diff`) steps File ‹ 1 of 3 › and
  Change ‹ 2 of 7 › (also `[` / `]` and ⌥↑ / ⌥↓), with a chip per file; the current change is
  outlined and long files fold until expanded. Review changes proper takes the tabs' place in the
  centre (`toggle_review`, `review_body`): Unified / Split, the steppers, how many files are
  viewed, the bot's done report as its summary with the checks as chips, each file with a Viewed
  box (only the current one open), comments on lines (click a line number), and **Request changes
  from {bot}** (the comments as one message in the task's chat), **Commit** and **Merge into
  {base}**. Viewed files (with the diff they were viewed at, so a changed file comes back
  unviewed) and comments are kept in the worktree's own git folder (`loomfox-review.toml`), never
  in the worktree. The bot's report is markdown, drawn as in a card (`render_text_compact`:
  bold, headings, lists; inline code keeps the UI font). Review changes closes, and what was read
  is forgotten (`forget_work`), once the worktree's folder is gone: after Merge, and after any
  read that finds the folder removed (a merge from the command line, the storage rule), so Merge
  never acts on a stale diff. A merge closes no tab and ends no program: the task's session rows
  keep their last state (Done) until you close them.
- **Skills** (Companies sidebar, `pages/skills_library.rs`): a table of the company's and the
  globe's skills (Loomfox's own are left out, with a note): Skill and description, Source with
  its key or folder, Version (else the commit, else when it was last edited) and any update,
  Used by (the bots that get it from that level) and Level. Search matches the name and
  description; chips filter by source (All, skills.sh, GitHub, Local) and level. **Check for
  updates** checks every skills.sh and git skill at once; a banner then says which have updates
  with an **Update** button for all of them. A row opens the skill's page: its files, the
  chosen file (`SKILL.md` first, front matter apart, Preview or Source), Source (from, key,
  version and commit, installed, folder and what it links to, update state), a switch per
  bot (off writes `skills_off`; a bot with its own copy can't be switched), and Remove,
  Open folder and Update. **Add skill** opens a dialog: search skills.sh, a git URL, or a
  folder; the bots that get it (unticked ones get it in `skills_off`); and where it is saved.

  **Land on main when approved** (`loomfox::land`, off by default; set by
  `project::set_land_on_main` from Settings, Code's Source control or `loomfox project
  land-on-main ID [--off]`, refused from a bot's session). Turning it on records the choice and
  the branch work lands on (the repository's default base, `origin/main` landing on `main`) in
  Loomfox's own state, `land-on-main.toml` next to `trusted-repos.toml`, with which repository
  it is (`git::repo_identity`: its folder, the `.git` folder's number on disk and, on Linux,
  when that folder was made, and its origin URL), and writes
  `land_on_main = true` into `project.toml` for people to read. Only both together, for that
  same repository, turn it on (`land::turned_on`): a `project.toml` a bot edited, another
  repository put in the project's place or a new origin lands nothing, and screens show the
  switch off. The time is there because Linux (ext4) gives a deleted folder's number to the
  next one made, so a repository deleted and made again in the same place would otherwise read
  as the same one; macOS (APFS) and Windows (NTFS) never do, so their keys are only the folder
  and the number. Hook trust (`trusted-repos.toml`, `git::trust`) uses the same key. A Linux
  repository recorded before the time was kept isn't carried over (you are asked again). Where
  the file system doesn't say when the `.git` folder was made, the key uses the folder's inode
  generation (`FS_IOC_GETVERSION`, which ext4, XFS and btrfs change when they give a number out
  again); with neither, the repository can't be trusted ("Loomfox can't tell this repository
  from one put in its place, so its hooks stay off") or land on main, never by its number alone.
  Removing the project (or undoing its add) forgets the record. Bots still work on their own task branches. With it on, the task page reads
  `land::seen_around` the diff it shows (where it lands, and the branch's head commit, read
  before and after the diff; kept only if both agree), its Approve says
  "Approve & land on {branch}" ("Landing on {branch}…" while it runs, off the UI thread), and
  `land::approve` gets what the page saw: if approving would now do something else (turned on or
  off since), it refuses with nothing changed. `land::land` then refuses before anything moves
  when the task isn't in review, its base isn't the recorded branch, its folder doesn't have its
  branch checked out, the branch or the folder's HEAD isn't the commit you saw, the folder has
  uncommitted work, or (with an origin, fetched just now) your main isn't exactly origin's main,
  listing commits only your main has, since the push would carry them (origin is fetched before
  your main is read). It merges that exact commit onto that exact main
  (`git::merge_commit_into`: main must still be there, checked again right before the
  fast-forward or by compare-and-swap with `update-ref`) and pushes that merge commit by its id
  (`git::push_commit`, `<sha>:refs/heads/main`) after checking its parents are origin's main and
  the commit you saw; a conflict or a dirty main checkout stops in the merge without moving
  main. A push that fails after the merge keeps main merged here,
  records `merged_commit` and keeps the folder and branch; the next approval checks that main is
  still that merge, a plain merge (`git::is_plain_merge`) of origin's main and the commit you
  saw, and only pushes. A refusal never changes the task's status: only a task still in review
  is held. Every failure
  leaves the task in Review with `blocked = { by = "you", reason = "Didn't land on main. …" }`,
  shows the reason as the page's error, and posts a note from Loomfox, "{id} didn't land on
  main", to Needs you (Mark read); a sign-in or certificate failure files the project's git
  access request instead (`note_git`). Code mode's Source control "Into main" section says
  "Lands on {branch} when you approve." (the recorded branch) with Open pull request and Merge as small secondary
  buttons; held, it shows the reason in apricot and the two as the main buttons again. A "Land
  on main when approved" switch sits there and in Settings › the project › Approved work. A
  bot's task prompt in such a project gets `land::BOT_NOTE` (don't merge, don't open a pull
  request, don't ask to merge) before `dispatch::FINISH`.

## Globes

A globe is one account on this Mac: `~/loomfox/globes/{account}/` with its own companies,
bots, memories and sign-ins. The window shows one globe at a time.

- **The active globe** is `view.globe` in `ui.json` (the folder name). At launch it follows
  `globes.launch` in `ui.json`: `"last"` (the default) opens the saved one, `{"always":
  "<account>"}` opens that globe when it exists, and `"ask"` opens the saved one with the switcher
  already open (when there are two globes or more). Otherwise it opens the first by folder name.
  `globes.opened` maps each account to the Unix time it last became active (at launch and on
  every switch). These are this Mac's habits, so they live in `ui.json`, not in `globe.toml`. `data::set_active_globe` keeps it (and its hue) in statics,
  because `data::load` runs on background threads; `data::load` returns only that globe's
  companies. A load that finishes after a switch is dropped.
- **Switching** (a switcher row, View › Globes, ⌥⌘1–9) saves the globe, loads its companies,
  selects the first and opens its Home page. Sessions of the other globe keep running; their tabs
  are kept by folder and come back when you switch back.
- **The switcher** is your light at the top of the rail. It opens a menu of the globes on this
  Mac (no caption over them): one row per globe with its light, name, "N companies · M bots" (or "Empty"), its shortcut and a
  check on the active one; then New globe… (⌥⌘N), Manage globes… (Settings › Globes), Show
  globes in Finder, and the globes folder.
  File has New Globe… and Show Globes in Finder too.
- **Your picture** is the starburst (`app/assets/god.svg`, from the landing page) turned to
  the globe's `[avatar] hue`: `atoms::starburst(hue, size)` rotates every colour in the SVG and
  caches one image per hue. A photo you uploaded wins over it. The six lights offered are the
  hues 0, 40, 100, 175, 250 and 310 (`globe_new::HUES`).
- **New globe** fills the window in three steps, with a preview on the right (its row in the
  switcher and its folder on disk):
  1. **Name**: the name and its light. Continue needs a name.
  2. **Contents**: Nothing yet, Skills and bots from the current globe, or An existing globe
     folder… (a folder picker). Create globe runs `globe_new::create` and switches to it.
  3. **Ready**: Start a company, Open a code project (in an empty globe this makes a company
     named after the globe first; the folder is added in the mode you are in, as File › Add
     Folder… does), or Later. Skipped linked skills are listed here.

  Escape or Cancel before Create globe leaves the current globe as it was; after it, Later or
  Escape stays in the new globe.
- **Settings › Globes** (`pages/globe_settings.rs`, the nav row after Agents; the page is 960px
  wide, the other pages 720px) has a New globe pill and a table: Globe (light, name, "Open now"
  on the active one, "N companies · M bots" or "Empty"), Folder (`globes/{account}`), Size
  (`cleanup::dir_size` on a background thread, which doesn't follow links; "…" until it is
  measured; it is measured again each time the page opens) and Last opened ("Today",
  "Yesterday", "N days ago" by local calendar day, or "Never"). Each row has Rename (inline;
  Enter or Save keeps it, Escape or Cancel drops it), Show in Finder and ···, which holds Open
  this globe and Move to Trash…. On the active globe Move to Trash… is disabled and the menu
  says "Switch to another globe first". Its confirm ends the globe's tabs (folders under the
  globe and its projects' code folders kept elsewhere) and the host's sessions working there,
  then calls `globe_new::trash` into `project::trash_dir()`; a check build refuses unless
  `LOOMFOX_TRASH_DIR` is set. The list, the switcher and ⌥⌘1–9 follow at once; an "Always open"
  choice for the removed globe goes back to "last". Below, "When Loomfox opens" has the three
  launch choices, with a menu of globes for Always open. There is no app-menu entry: settings
  pages have none (only Settings…). Settings, this page included, opens in an empty globe too.
  Probes: `settings-tab-globes`, `gs-new`, `gs-row-N`, `gs-rename-N`, `gs-finder-N`, `gs-more-N`
  (its menu's items are `dropdown-item-0` Open, `dropdown-item-2` Move to Trash…),
  `gs-rename-field`, `gs-rename-save`, `gs-rename-cancel`, `gs-trash-confirm`, `gs-trash-cancel`,
  `gs-launch-last`, `gs-launch-always`, `gs-launch-pick`, `gs-launch-ask`, and `globe-manage` in
  the switcher. The state line has `gs=(renaming, trash, globe count)`.
- **Approvals waiting in other globes**: `data::globes` counts each globe's waiting approvals
  (`Approval::waiting`, every company) on each refresh. The switcher shows "N approvals waiting"
  under a globe's counts, the rail's globe button gets an orange dot (its tooltip says how many)
  when another globe has some, and Needs you lists each such globe above its tabs. Clicking one (or
  its Switch, a Tab stop) switches to that globe and opens Needs you on its All tab, on the first
  company with an approval waiting. Probes: `inbox-globe-N` (the Nth listed).
- **The command line** sees every globe's companies. `LOOMFOX_GLOBE=<folder or name>` keeps it to
  one globe.

## First-run setup

On first launch the window shows setup, one step at a time: **Welcome** (the company, or a name
for a new one), **Agents** (the agent CLIs on the login shell's PATH with their versions; missing
ones get "How to install", which only opens the vendor's docs), **Command line** ("Install
command" links `~/.local/bin/loomfox` to the bundle's CLI; the login shell, `$SHELL -lic`, is
asked for its PATH with a 10 s timeout; if `~/.local/bin` is missing, "Add to ~/.zshrc" (or
`~/.bash_profile`, fish's `config.fish`) appends one `# Added by Loomfox` block after a confirm,
and "Copy line" copies it; then `loomfox status` runs in a new login shell), **Skills** (the
Loomfox skill for each agent found: `~/.claude/skills/loomfox-cli/SKILL.md` for Claude Code,
`~/.agents/skills/loomfox-cli/SKILL.md` for Codex and the agents that share it, and Cursor's,
Droid's, Grok's and Kiro's own folders when they exist) and **Done** (a summary, Open Loomfox,
and Try it: Claude Code asked to use the CLI).

The first step ("Add your name and picture.") says once what a globe is ("A globe is your
workspace. It holds your companies, bots and what they remember."), then asks for your picture
(one of six lights, or Upload a photo), Your name, and Globe name, which defaults to "{first
name}'s globe" (or "My globe") with its folder underneath. Continue names the active globe, or
makes the first one with `globe_new` when there is none. Done says "Your globe is {name}. To add
another, use the globe menu at the top left."

- **Keys**: ⌘↵ continues; Escape asks "Skip setup?" (Skip / No, keep going). "Set up later"
  finishes setup as it is. Each step shows Done, Needs action or Skipped and why.
- **The skill's version**: the installed copy has a `<!-- loomfox-skill version=… sha=… -->` line.
  A copy from another build is updated as is; a copy you edited is only replaced from its
  Replace… confirm, which says how many lines differ. A skill folder that is a link is left alone.
- **Afterwards**: while the command or the skill is missing, a Finish setup card (bottom left,
  closable) and a "Finish setup" footer chip open setup at the missing step; when a
  new build brings a new skill, they say "Update Loomfox skill". Setup opens again from Settings ›
  Setup and from the + menu's search ("setup"). Someone who used Loomfox before setup existed
  sees the card, not the full flow.
- The same code runs `loomfox setup` and `loomfox skills`. Setup state is in `ui.json`
  (`setup`). Agents are never installed, and `/usr/local/bin` isn't offered (Orca installs
  there with an admin prompt; Loomfox keeps to `~/.local/bin`).

## Tab kinds

Each row's tab bar can hold five kinds of tab. Only terminals run a process, show a status and
write session records.

- **Terminal**: a shell or an agent (see loomfox-term).
- **Markdown**: opened from Files (`.md`, `.markdown`, `.mdx`) or with the quick row's Markdown
  button, which creates `untitled.md` (or `untitled-2.md`, ...; never overwrites) in the selected
  fox's folder (`repo/` for You) and opens it in Source. Preview draws headings, paragraphs,
  bold/italic/strikethrough, inline code, links, lists (with task boxes), quotes, code blocks,
  rules and tables with GPUI elements (pulldown-cmark). Source is an editable text area; ⌘S or
  the Save button writes the file, and the tab title shows `•` while unsaved.
  Links: http, https and mailto open in the default browser or mail app. A relative link opens
  in a Loomfox tab only if it resolves to a file inside the company folder (`..` and symlinks
  that leave it are refused). Every other scheme (`file:`, `javascript:`, `vscode:`, ...) does
  nothing. Hovering shows the destination, or "Link type not allowed".
- **File viewer**: any other file from Files, read-only. Text in mono with line numbers (the
  first 2 MB, 13px on 22px lines), images drawn, other binary files described (NUL byte in the
  first 8 KB). Its path bar starts at the project's folder (folders muted, the name bright),
  then the git letter and "read only", or for an image its size and bytes.
- **Browser**: a WKWebView (wry) placed as a native child view over the tab's area. URL bar with
  back, forward and reload; Enter navigates. A bare port (`3000`) becomes
  `http://localhost:3000`, `localhost:…` and `127.0.0.1…` get `http://`, something with a dot
  gets `https://`, anything else is a Google search. A new tab shows the URLs opened this run
  (memory only). The page is hidden when its tab isn't showing, in other modes, and while the
  + menu, Agent settings, New fox or Add fox is open (GPUI can't draw over a native view). The
  web view only loads http, https, about, data and blob URLs, so pages can't hand links to
  other apps. In Code mode the tab has its own chrome (`BrowserView::set_code_chrome`, set by
  the shell each frame; the Companies task page keeps the plain look): icon buttons, the
  address bar, a "{bot} · driving" chip on a bot's tab (or "You · driving" while it waits on
  your sign-in), Take over for a step waiting on you, and a status line under the page. A
  sign-in step shows a banner instead of the strip: "Sign in, then hand the tab back to
  {bot}", "{bot} can't see this tab or what you type. The sign-in stays with {company}.",
  with Cancel (deny) and Hand back to {bot} (I signed in).
- **Mobile**: the iOS Simulator (`loomfox_core::simulator`; every program goes through its
  `Backend` trait, so tests use `Fake`). With no device the tab lists the iOS simulators
  (`simctl list devices available -j`, booted first, "from Xcode 26.4", "On · Fern is using it")
  and the Android emulators `emulator -list-avds` finds (listed only; none: "No Android emulator
  found…" with How to set it up). Picking one that is off boots it and shuts it down again when
  the tab closes. On a device: a toolbar (device ▾ to switch, Home ⇧⌘H, Rotate ⌘→ through the
  Simulator app's Device › Rotate Right, Dark appearance, Screenshot ⌘S and Record video into
  the task's files or the row's `screenshots/`, the worktree's Xcode project and Run ⌘R to
  build, install and launch it, Open a link, "You · driving"), the stage (`simctl io
  screenshot` 4 times a second), the "Use it like a phone" hints, and the app's log
  (`log stream --style compact` for its process, with error and warning counts). Input goes
  through `idb` when it is on the login shell's PATH: a click taps, a drag swipes (stage points
  mapped to device points through the fitted picture, its scale and which way it is turned),
  typing (IME included) goes to the app while the stage has focus, Esc gives the keyboard back.
  Without idb the tab mirrors the screen and shows the install line instead.
  Bots drive it with `loomfox simulator list|boot|screenshot|tap|swipe|type|button|openurl|
  install|launch` (`--device`, `--why`, `--worker`, `--task`): each step goes over
  `simulator.sock` (`loomfox_host::simulator`) to `simulator_bridge.rs`, which runs it in the
  bot's own Mobile tab in its task row. `simulator::gate` decides first: your sessions go; a
  bot's first step in a task files a `kind = "simulator"` approval (Needs you, the bell, a
  banner, and the card over the stage: Allow for this task / Allow once / Don't allow, exit 4
  while it waits); erasing, location, privacy, sign-in and installing an app from outside the
  bot's worktree (`install-other`) ask every time; a decline is refused for a day (exit 3).
  While a bot drives the toolbar shows "Fern · driving" with Take over, its steps list in the
  side panel, "Fern tapped 10:30" marks its last touch (`idb ui describe-point`), and your
  input is paused. Take over refuses the bot's next step ("The user took over…", exit 3) until
  Give back to Fern; the input comes back to you by itself 2 minutes after the bot's last step.
  Every answer carries the app's last 20 log lines.
- **Footer** (32px, mono): a meter per signed-in agent plan (its most used window, "23% · 5d
  18h"; the word "Plans" when there are no readings), the company's spend this month against
  its budget, "Needs a look" with up to three bots (paused first, then those past their
  budget's alert, most used first), and `All N bots ⌄`. That opens the **bot budgets** sheet:
  the company's meter and what is unassigned, Find a bot, Most used / Name, the bots needing a
  look (with Raise to $N, which raises and resumes) and those under the alert. Clicking a bot
  opens its budget in Settings. Amounts are dollars a month, from `usage/<month>.jsonl`.

## The + menu

A popover under the tab bar's `+` (360px):

1. **Search**, focused on open. Typing filters one result list grouped as Open tabs (jumps to
   the tab), Agents (starts it) and Files (the company folder, without `repo/`, `worktrees/`,
   `sessions/` and hidden entries, at most 2000). The last row is "Run `<text>` in a new
   terminal". Ranking: exact, then prefix, then word start, then substring, then letters in
   order (labels only; a tab's fox/branch or a file's folder counts only as a substring, at a
   quarter). ↑/↓ move,
   Enter runs, Esc closes. Picking a file marks it in the Files panel and opens it in a tab.
   "Set up Loomfox…" is found here ("setup").
2. **Quick row**: a terminal icon (tooltip "Terminal ⌘T"), Browser, Markdown file and Mobile
   (see Tab kinds), and a gear for Agent settings.
3. **Agents**: one row per agent that is switched on and found on the login shell's PATH, with
   its mark and name. The default agent shows ⌘⌥T. Clicking the row starts it right away as the
   selected row. `›` (or →) opens **"{agent}, as a bot"** to the menu's left: this worktree's
   bot first ("this worktree · N open"), then the project's bots, four at first and then
   "All N bots…"; a bot past its budget's alert shows its percent. "No bot, plain {agent}" runs
   it as you. Every choice runs in the selected row.
4. **Other agent CLIs**: agents that are switched on but not on the PATH, folded under one row.
   Unfolded they are dimmed and marked "Not installed"; hovering shows the install command from
   the agent's docs and clicking copies it. Agents switched off in Agent settings are hidden.
5. **Agent settings…**.

Built-in agents:

| Agent | Command | Status from |
|---|---|---|
| Claude Code | `claude` | Loomfox's hooks |
| Claude Agent Teams | `claude` with `CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS=1` | Loomfox's hooks |
| Codex | `codex` | `notify` |
| Gemini CLI, Cursor Agent, Grok, OpenCode, Amp, Aider | `gemini`, `cursor-agent`, `grok`, `opencode`, `amp`, `aider` | the process (running or exited) |
| Factory Droid, Qwen Code, Goose, GitHub Copilot CLI, Crush, Kiro CLI | `droid`, `qwen`, `goose`, `copilot`, `crush`, `kiro-cli` | the process (running or exited) |
| Devin CLI | `devin --config <the tab's copy of the user's config>` | Loomfox's hooks |

Commands and install lines come from each agent's README or docs (checked 2026-12-03). Cursor's
installer now links `agent` and keeps `cursor-agent` as the older name; Loomfox looks for
`cursor-agent`.

The agent-teams variable is from Claude Code's docs
(https://code.claude.com/docs/en/agent-teams).

What each agent's CLI can be handed is its catalog entry's `caps` (`loomfox_core::agents::Caps`),
and every launch, one-shot call and page reads that, never the agent's id:

| Agent | Model | Worker's instructions | Connectors (MCP) | Skills | One-shot / read-only run |
|---|---|---|---|---|---|
| Claude Code, Claude Agent Teams | `--model` (Opus, Sonnet, Haiku) | `--append-system-prompt` | `--mcp-config` | `--plugin-dir` | `claude -p` / yes |
| Codex | `-m` (typed; Settings › Agents' default) | `-c developer_instructions` | `-c mcp_servers.…` | index in the instructions | `codex exec` / no |
| Gemini CLI | `-m` (typed) | before the first prompt | none | index in the instructions | no |
| Cursor Agent | `--model` (typed) | before the first prompt | none | index in the instructions | no |
| Grok | `-m` (typed) | `--rules` | none | index in the instructions | no |
| Others, custom agents | none | before the first prompt | none | index in the instructions | no |

Gemini CLI (0.72.0), Cursor Agent (2026.01.23) and Grok (1.0.89) were checked with `--help`;
none takes MCP servers on its command line (only its own `mcp` subcommand and settings files),
so a worker's connectors don't reach them. "Before the first prompt" means the worker's
instructions are put ahead of the task prompt (typed in, or the prompt argument), as
Paperclip's gemini and cursor adapters do; a tab opened without a prompt gets them typed in.
The first prompt goes on the command line for agents with `prompt_arg` (Claude Code, Codex,
Devin cloud) and is typed in for the others; `folder_trust` (Codex only) passes its trust
override for a folder Loomfox made. Claude Agent Teams is `variant_of` Claude Code: it shares
its logo and skills, and onboarding lists only Claude Code. A session at a choice says
"<agent> is asking something" with the agent's name, a custom agent's from agents.toml.

When a launch names no agent and the worker has none, `catalog::default_agent` picks: the last
agent started (the app only), else the best recommended installed one (Claude Code, Codex,
Gemini CLI, OpenCode, in that order: each spec's `recommended`), else the first installed.
With none installed, the CLI, the host and the app say "No agent is installed…". The login
shell's PATH is read again after five minutes, and the host reads it again at once when it finds
no agent, so an agent installed while the host is up is picked without a restart. A bot on an
agent with no one-shot mode that is asked to draft (the CEO in Hire or New company, a
workflow's lead) gets a message naming its agent and the ones to switch it to.

Agent marks are each tool's own logo, used only to show which tool it is (files and sources in
`app/assets/agents/SOURCES.md`; each logo is a trademark of its owner). One-colour marks from
Simple Icons are tinted with the brand colour on a neutral tile (black brand colours are drawn
light); full-colour app icons from the vendor are drawn as they are. Claude Agent Teams is the
Claude mark with a small team badge. Crush (no official mark found) and custom agents get a
letter tile. The + menu, Agent settings, tabs and the sidebar line all use the same mark.

The login shell's PATH is read once in the background (`$SHELL -lc`, between markers, so startup
output such as conda's `(base)` doesn't matter). Each agent's command is looked up on it. The
lookup runs again when Agent settings opens or changes.

### MCP servers (the right panel's plug tab, Settings › Connectors › Your agents)

`loomfox_agents::mcp` reads every MCP server Claude Code and Codex have: `~/.claude.json`
(`mcpServers`, and `projects[<folder>].mcpServers` for local scope), the folder's `.mcp.json`,
plugin `.mcp.json` files from `~/.claude/plugins/installed_plugins.json`, and Codex's
`~/.codex/config.toml` `[mcp_servers]` (both honour `CLAUDE_CONFIG_DIR` / `CODEX_HOME`). Statuses
and claude.ai connectors come from `claude mcp list` (`name: target - ✓ Connected`, matched by
its words: Connected, Needs authentication, Failed, Pending approval), run off the UI thread
with a 45 s limit, its process group killed when over. The app reads it when the tab opens,
when the selection moves, on Check again, and after each change; never per frame. Codex servers
aren't health-checked (no status command); they show their source.
- `claude mcp list` health-checks servers by starting them, so it runs in the session's folder
  only when Claude Code trusts that folder (`hasTrustDialogAccepted`, read with
  `folder_trust::claude_trusted`). Otherwise it runs from the home folder, the folder's own
  servers (project and local) show Not checked, and a card names the folder with Check servers
  in <folder>, which runs it there once (nothing is written).
- Its lines are read only from Claude Code `mcp::MIN_CLAUDE` (2.1) on (`claude --version`); an
  older or unreadable version leaves every server Not checked. A name printed twice saying
  different things, or a line with a control character, is Not checked too.

The tab (`organisms/mcp_panel.rs`) lists the active tab's agent's servers (Claude Code, or Codex
for a Codex tab; Claude Code in the folder when no agent tab is in front): problems first (Needs
sign-in, Stopped at start), a server added from Loomfox in the last 30 minutes on top until it
connects, then by name. Find a server filters as you type; All / Need you / Yours / Accounts
(claude.ai) / Plugins filter (a source chip shows only when it has servers). Clicking a row opens
its details (address, where it is used, Edit, Add to Codex / Claude Code, Sign out, Remove, or
who keeps it); a stopped one opens why it stopped. Hovering a row without a button of its own
shows ⋯ (the details), and Turn off on a plugin's server (`claude plugin disable
<name>@<marketplace>`, which turns off the whole plugin). The server keeps the full id it was
read with (`Scope::Plugin("name@marketplace")`); one only `claude mcp list` named has a bare
name, and Turn off then picks the one turned-on plugin of that name, or asks Which one? with
each id when there are more. A plugin turned off (`enabledPlugins` false in Claude Code's
`settings.json`, read only) brings no servers, so its rows go.

A row's name is the config key as written ("forge-db", "elevenlabs"), except a service known by
its URL's host or its command's package (`mcp::known_service`: api.elevenlabs.io is
"ElevenLabs"), and only when the key names it. The logo is the connectors list's, found by the
same address or package only (`Server::catalog_id`), else a letter tile: a server called
`github` somewhere else isn't GitHub.

Changes go only through the agents' own commands, run with the agent PATH, never a shell.
Add server opens a menu (`organisms/mcp_add_menu.rs`): Paste a URL or command (the form below),
Use a connected account and Import from another app.
- **Use a connected account**: the claude.ai servers `claude mcp list` shows, as rows with Sign
  in, and Open claude.ai connectors (claude.ai/settings/connectors) to add more. Codex has none.
- **Import from another app**: `mcp::find_imports` reads, and only reads, Codex's config (Claude
  Code's for a Codex session), Cursor's `~/.cursor/mcp.json`, Claude Desktop's
  `claude_desktop_config.json` and VS Code's `Code/User/mcp.json` (`servers`) under
  `platform::app_support` (`~/Library/Application Support`, `%APPDATA%`, `~/.config`). It
  leaves out what the agent has (by name or address), repeats, VS Code entries that ask for an
  `${input:…}`, and for Codex remote servers with headers. Ticked ones are added for all
  projects: `claude mcp add-json --scope user <name> -` with the JSON on stdin (so env and
  headers aren't on the command line), or `codex mcp add` without their values (the result
  names the keys to set in Codex).
- **Add server**: a URL, a command, or a whole pasted `claude mcp add …` line
  (`mcp::parse_add`, quote-aware; `-t`, `-s`, `-e`, `-H` read). Name comes from the URL's host.
  Use it in: All projects (`--scope user`) or Only <project> (`--scope local`, run in the
  session's folder; Claude Code keys local scope by folder, so each worktree has its own).
  Add writes into every installed agent (`mcp::add_plan`): Claude Code always, Codex when
  `codex` is on the agent PATH (`codex mcp add <name> (--url <url> | -- <command>)`), Gemini CLI
  when `gemini` is (`gemini mcp add --scope user --transport … <name> <url or command>`). Only
  Claude Code keeps a server for one project, so Only <project> leaves the others out, saying
  so. A line per agent says how it went; one failing leaves the others added.
  Every Claude Code add, move, copy and edit is `claude mcp add-json --scope … <name> -` with
  the JSON on stdin. Codex and Gemini take env and headers only as arguments, which any process
  can read in `ps`, so they get the server without those values and the line names the keys to
  set there. Every command is a `mcp::Step`; the `no_action_puts_a_secret_value_on_a_command_line`
  test runs each action against recording stubs.
  Edit removes and adds again in each agent that has it (`mcp::edit_plan`). The form shows the
  address only; an edit keeps the old headers only for the same origin (scheme, host and port,
  never https to http) and the old env only when the command and every argument are exactly the
  same (`mcp::may_keep`: another docker image or an injected `--package` would hand the
  secrets to other code). Kept from before lists their names, never the values, each with × to
  leave it out; what isn't kept is named (`mcp::dropped_keys`), to type again.
- **Sign in**: `claude mcp login <name>` in a pty of its own (Claude Code opens the browser).
  The row spins; Open it again reopens the first https URL it printed; Cancel hangs it up.
  It succeeded when it exits 0 or prints "Authenticated with". Loomfox never sees the password.
- **See why** (Stopped at start): opening it starts nothing. It shows the exact command (and the
  names of its env) and Run it; then Loomfox starts the command itself for 4 s with its env and
  shows what it printed and its exit code (a remote server: that it couldn't connect). A missing
  `$VAR` is named. Try again, Edit, Remove. `mcp::why_gate` decides what may be started:
  only servers read from your own settings files (`~/.claude.json`, Codex's `config.toml`), and
  a project's (`.mcp.json`, in the session's folder or any folder above it) only when that folder
  is trusted and your own settings approve it (`mcp::project_approved`: `enabledMcpjsonServers` /
  `enableAllProjectMcpServers`, not `disabledMcpjsonServers`, in `~/.claude.json` for that folder
  or `~/.claude/settings.json`; never the repository's own `.claude/` files). A server only
  `claude mcp list` named (`Scope::Listed`), a plugin's or claude.ai's is never started. It runs
  in its own folder (a local or project server's, which Claude Code must trust; home for every
  project's), never the session's, and the question names that folder. What was asked and seen
  is kept by `mcp::server_key` (folder, scope, name and transport) and dropped on reload for any
  server that changed; Run it passes what you were shown, and `mcp::why_checked` refuses and asks
  again unless the gate still gives exactly that.
- **Restart to use X**: `mcp::Seen` (state dir `mcp.json`) keeps when each server was first seen,
  added or signed in from Loomfox, and when a session was restarted. A server whose time is
  after the session's start (its first record, or its restart) shows the notice; Later hides it
  for that session. Restart and continue (`loomfox_host::recover::stop_for_restart`, then
  `start_restarted` on the UI thread) marks the session host_lost, stops its agent and starts it
  again in the same tab with its resume flag, as an interrupted session is recovered. A session
  with no conversation to resume isn't restarted. While the agent is Working it asks first:
  Restart when it's done (waits for it to stop working), Restart now, Cancel.

The tab's title ("MCP servers ⌄") switches to **Plugins** (`organisms/mcp_plugins.rs`;
Install a plugin in Add server's menu opens it too). `loomfox_agents::plugins` reads Claude
Code's `~/.claude/plugins/known_marketplaces.json`, each marketplace's
`.claude-plugin/marketplace.json` and `installed_plugins.json` (under `$CLAUDE_CONFIG_DIR` when
set). A card counts what the plugin holds from its folder when it is on disk (the install, or a
`./…` source inside the marketplace): `.mcp.json` servers, `skills/*/SKILL.md`,
`commands/*.md`, `agents/*.md` (subagents) and `hooks/hooks.json` events, with its
`.claude-plugin/plugin.json` and catalog entry merged in. Hooks fail closed: `hooks` may be an
object of events, a file of the plugin's folder, or a list of either; any other shape, a file
that can't be read, or a `hooks/hooks.json` or `plugin.json` that is there but isn't JSON counts
as Can run hooks. `commands`, `agents` and `skills` given as a path, a list or an object by name
all count; any other shape (or an unreadable `plugin.json`) sets `Parts::unrecognised`, and the
plugin is not All agents.
A plugin not on disk shows Contents unknown until installed (`Parts::known` false): its entry's
claims aren't shown, and it is never All agents. A `./…` source is used only when it is plain
names and, links followed, still inside the marketplace's folder (`plugins::inside`); anything
else (absolute, `..`, `\\`, a drive) leaves the contents unknown. Plugin and marketplace names
must match `^[A-Za-z0-9][A-Za-z0-9._-]*$`, others are skipped, so none reads as a flag
(`claude plugin`'s `--help` documents no `--`), and Add marketplace refuses a source starting
with `-`. A plugin's `source` is parsed once into `plugins::Source` by its kind: a string is a
folder of its marketplace; `github` gives repo (and ref), `url` a URL, `git-subdir` a URL
and path, `npm` a package (and registry), `directory`/`file` a path. Any other kind, or an
object missing what its kind needs, is Unknown source, never replaced with the marketplace's
source. Each card shows its marketplace and where that comes from; brand logos and proper
names only for `claude-plugins-official` from `anthropics/claude-plugins-official`
(`plugins::OFFICIAL`), any other plugin a letter tile and its name as written. All agents: its
files hold only MCP servers and skills; else Claude Code only. Such a plugin, once installed,
offers Add its servers to Codex: it first lists each server, named `<plugin>-<name>`, with its
command or address, and adds them (copied as Add copies them, secret values left out and named)
only when confirmed. If Codex's config already has one of those names it adds nothing and says
which (`mcp::plugin_codex_servers`), and it checks again when it runs, so nothing of yours is
overwritten. Chips: All, Claude Code, Codex and Gemini (the last two: All agents plugins; they
only filter), and the selected company's name: the marketplaces added from Plugins while that
company was selected, kept in its folder's `plugins.toml`. Install asks first, naming the full
`name@marketplace`, where the plugin itself comes from and, on its own line, its marketplace and
that marketplace's source, and Can run hooks or Contents unknown; then runs
`claude plugin install <name>@<marketplace>`; Add marketplace runs
`claude plugin marketplace add <source>`. A plugin turned off shows Off and Turn on
(`claude plugin enable <name>@<marketplace>`). Install runs with no terminal: a plugin that
installs by running a command its marketplace declares makes Claude Code ask first, which it
can't without a terminal, so it fails and its error shows (Loomfox never passes `-y`).
Probes: `plugins-turn-on-<n>`, `mcp-title`, `mcp-switch-servers|plugins`,
`mcp-menu-plugin`, `plugins-install-<n>`, `plugins-confirm-<n>`, `plugins-confirm-go`,
`plugins-confirm-cancel`, `plugins-confirm-source`, `plugins-confirm-market`,
`plugins-origin-<n>`, `plugins-to-codex-<n>`, `plugins-codex-confirm-<n>`,
`plugins-codex-server-<n>`, `plugins-codex-taken`, `plugins-codex-go`, `plugins-codex-cancel`,
`plugins-filter-…`
(`plugins-filter-company`), `plugins-add-market`, `plugins-market-input`, `plugins-market-go`,
`plugins-search`.

Settings › Connectors has Bots (the company's connectors, unchanged) and Your agents: the same
servers for the whole Mac in a table (Server, Set up in, Use in, Status), filters and search, Add
server. Manage opens a row: Use it in (remove and add in the other scope), Add to Codex / Claude
Code, Give to bots (what Bots' Add MCP server does), the open sessions that started before it with
Restart and continue, and Sign out (`claude mcp logout`) / Remove. claude.ai and plugin servers
can't be signed out or removed from here; the row says who keeps them.

### Agent settings and `agents.toml`

The dialog lists every agent with its mark, command, "Found at /path" or "Not installed", and an
on/off switch. Agents that are off are left out of the menu. Custom agents can be edited or
removed. "Add agent" takes a name, a command and optional args (split on spaces).

Changes are saved to `{LOOMFOX_ROOT or ~/loomfox}/globes/{account}/agents.toml`, the globe of the
selected company. The file is written only by these actions. A missing file means "built-ins,
all on". If the file can't be parsed, the dialog shows the error and the built-ins are used.

```toml
[[agent]]
id = "gemini"        # a built-in's id: only switches it
enabled = false

[[agent]]
id = "my-agent"      # anything else: a custom agent
name = "My agent"
command = "my-agent"
args = ["--fast"]
enabled = true       # optional, defaults to true
```

The format is defined in `crates/loomfox-core/src/agents.rs`.

### Bots on Ollama

A Claude Code or Codex bot can run on a local Ollama model instead of the agent's cloud. Only
agents whose `Caps::ollama` isn't `Ollama::None` get the option: Claude Code (and its Agent Teams
variant) and Codex. The bot page's Agent card has a Runs on line ("Claude Code's cloud" or
"Ollama"); on Ollama the model is a typed tag (`qwen3-coder`, `gpt-oss:20b`,
`hf.co/user/repo:Q4_K_M`), checked like any model (`hire::check_model`: no leading `-`, no
whitespace or `=`). The bot's `fox.toml` gets `runs_on = "ollama"` next to `model`. Under it the
page says where it runs (this computer, another one, or Ollama's cloud for a `:cloud` / `-cloud`
tag) and asks for a context length of 64k or more. A DM to a bot on Ollama that stops without
a reply says so with the likely cause (context under 64k, or a model too small) and how to
raise it; Loomfox can't read the server's context length, so it says "likely".

The server's address is the globe's, set only in Settings › Agents ("Ollama for bots"), stored as
`[ollama] host = "…"` in the globe's `agents.toml`; unset means `http://127.0.0.1:11434`. Only an
`http(s)` address with a host and nothing else (no user, query or fragment) is taken; one that
isn't this computer gets a plain warning. A bot, its template or a file in its folder can't set
it: `ollama::host_for` reads only the globe's `agents.toml`.

`worker::session_args` puts it on for every launch path (the app's tab, `loomfox agent launch`,
the wake loop and a task's start through `summon::start`, and `recover::build` for resumes and
restores), as `SessionSetup { args, env }` applied with `put_on`; one-shot calls (Hire's
Generate, the new company's drafts, a DM's answer) go through `hire::one_shot_call_on`, and the
workflow dry run (the lead reads the company) through `notes_skill::Agent::put_model_on`. A
note's skill runs as you, never as a bot, so it stays on your agent's cloud:

- Claude Code: `--model <tag>` and, in the process and in its one `--settings` `env` (so a login
  shell's exports can't win), `ANTHROPIC_BASE_URL=<host>`, `ANTHROPIC_AUTH_TOKEN=ollama`,
  and emptied `ANTHROPIC_API_KEY`, every provider switch (`CLAUDE_CODE_USE_BEDROCK`,
  `_ANTHROPIC_AWS`, `_ANTHROPIC_GOOGLE_CLOUD`, `_FOUNDRY`, `_MANTLE`, `_VERTEX`) and
  `ANTHROPIC_CUSTOM_HEADERS` (`ollama::CLAUDE_CODE_CLEARED`), and the tag
  for `ANTHROPIC_MODEL`, `ANTHROPIC_DEFAULT_{OPUS,SONNET,HAIKU,FABLE}_MODEL`,
  `ANTHROPIC_SMALL_FAST_MODEL`, `CLAUDE_CODE_SUBAGENT_MODEL`, `CLAUDE_CODE_AUTO_MODE_MODEL` and
  `CLAUDE_CODE_WEB_SEARCH_MODEL`, so no side call goes to Anthropic or uses your login.
- Codex, whatever the address: `-c model_providers.loomfox_ollama={name="Ollama",
  base_url="<host>/v1",wire_api="responses"} -c model_provider="loomfox_ollama" -m <tag>`.
  Never `--oss`: its built-in provider takes its address from `CODEX_OSS_BASE_URL` or
  `CODEX_OSS_PORT`, which a login shell could export. Never `ollama launch codex` or a profile
  file; the globe's Codex model never replaces the tag.

A bot set to Ollama with no usable tag, or whose `runs_on` can't be read (a broken `fox.toml`,
a value that isn't a word, a word Loomfox doesn't know), doesn't start (the tab says why, the
CLI and wake loop return the error); it never falls back to the cloud. A DM's answer from a bot
on Ollama goes to Ollama on any agent that can run there (its own, or Codex or Claude Code
picked for the DM), and those pills offer only its tag; an agent that can't run there (Gemini),
picked by you, says "on its own cloud" in the pills and keeps its own model. A tag's mark is
read from the tag, not "Anthropic" or "OpenAI" because of the agent. Plan usage reads the
vendors' own plan endpoints, so runs on Ollama never count there.

### Devin cloud

"Devin (cloud)" (`devin-cloud`) is a built-in agent that runs a task as a session in Devin's
cloud instead of a local terminal. Its command is `loomfox devin run`, so it starts, takes a
prompt and shows in a tab like any agent. The code is in `crates/loomfox-agents/src/devin_cloud.rs`
(the API client, over `curl`), `crates/loomfox-cli/src/devin.rs` (the commands) and
`crates/loomfox-core/src/devin_cloud.rs` (the key).

- **Key:** a Devin API key (a service user's key or a personal access token). Agent settings →
  "Devin cloud" saves it in the Keychain (service "Loomfox Devin cloud"), and Check asks Devin
  which organization it belongs to. `loomfox devin login` (reads the key from a pipe, never from a
  terminal, which would show it), `status` and `logout` do the same from a terminal.
  `DEVIN_API_KEY` in the environment wins over the Keychain. The organization comes from `GET /v3/self`, or from `DEVIN_ORG_ID` when set. The key goes to
  `curl` on its stdin, never on a command line, and is never printed.
- **Run:** `loomfox devin run [prompt]` creates a session (`POST /v3/organizations/{org}/sessions`,
  tagged `loomfox`) with the prompt plus the folder's `origin` and its branch when `origin` has it,
  prints its link, then checks it every 10 seconds. Devin's messages are printed as they arrive; a
  line typed in the tab is sent to Devin, and a bracketed paste (an answer from the task page) is sent as one message.
  `LOOMFOX_DEVIN_API` points it at another server.
- **Stop:** closing the tab (SIGHUP), SIGTERM or Ctrl-C archives the session
  (`POST …/sessions/{id}/archive`): Devin stops working and nothing is lost, and a message wakes
  it. Stop is watched on its own thread, so a slow poll doesn't delay it, and each `curl` runs in
  a process group of its own, so the call finishes after the host's 2-second kill. Stop waits
  (up to 1.5 seconds) for a message being sent or a finished run being reported, so it doesn't
  archive under a message (which would wake the session) or exit halfway through the report.
  Pause stays
  local: SIGSTOP can't be caught, so the session keeps working while the tab is paused. Closing
  a paused tab still archives it: the host follows SIGHUP with SIGCONT, as a shell does.
- **Status:** `running` is Working; `waiting_for_user` and `waiting_for_approval` are Needs You,
  with the session link (Loomfox never approves anything in Devin); `finished` and `exit` are
  Ready; `suspended` for inactivity or on request is Idle (a message wakes it); `error` and any
  other suspension are Failed.
- **Tasks:** on a task in a GitHub repository it needs `gh`, signed in (it says so and doesn't
  start otherwise): the task merges on GitHub, and only `gh` shows its pull request and sees it
  merge. When started for a dispatch, a pull request Devin opens on the project's GitHub repo
  is attached to the task (if it has none) and marked `merges_on_github`, and when the session finishes, Devin's last message,
  its pull requests and the link are the report, handed to the same step as `loomfox done`.
  Devin's commits are on its pull request's branch, not the task's, so such a task merges on
  GitHub: the task page hides Review changes and Merge… (the PR button opens the PR),
  `task::merge` and `loomfox task merge` refuse it, and the PR check marks it Done when GitHub
  merges it.

Devin's MCP server is offered on the company's Connectors page as "Devin". Adding it writes a
`connectors.toml` entry with `url = "https://mcp.devin.ai/mcp"`, `bearer_env = "DEVIN_API_KEY"`
and `header_env = { X-Org-Id = "DEVIN_ORG_ID" }`: Claude Code gets an
`Authorization: Bearer ${DEVIN_API_KEY}` header and an `X-Org-Id: ${DEVIN_ORG_ID:-}` header, and
Codex gets `bearer_token_env_var` and `env_http_headers`, so each reads the key and the
organization from its own environment and the key never lands in a file. A key in more than one
organization needs `DEVIN_ORG_ID` set.

**Connectors** (`pages/connectors.rs`) is the connectors list, Usage this month beside it, and an
Add MCP server button. Model tokens are on Spend.

- **Usage this month** lists each usable connector with a usage source
  (`loomfox_core::connector_usage`), in its service's own unit: used, left, a bar of used against
  used plus left, when it was read, and Refresh. A connector declares its source with
  `usage = "higgsfield"` in its `[[connector]]` table; one whose id or list entry is `higgsfield`
  needs none. Connectors without a source aren't listed; with none at all, the card says so.
  - Higgsfield is read through its CLI, which keeps its own sign-in (no key passes through
    Loomfox): `higgsfield account status --json` (`credits` left) and `higgsfield account
    transactions --json` paged back to the month's start (used = credits out less refunds;
    `grant`s aren't use). `LOOMFOX_HIGGSFIELD` names another program to run in its place.
  - YouTube has no source: its API quota has no endpoint that reports use.
  - Readings are cached, numbers only, in `companies/{c}/connectors/usage.json` by connector id
    (`used`, `left`, `unit`, `period`, `checked`). Opening the page reads again any never read or
    older than an hour, off the UI thread; a failed read shows on its row until Refresh.

- **Connectors**: the company's own servers (`companies/{c}/connectors.toml`), each with the
  bots that have it, Share and Remove, then the globe's (`globes/{account}/connectors.toml`, the
  same `[[connector]]` tables). A globe connector is off in every company until switched on
  there: its pill (Switched on / Off here) adds or removes its id in the company's
  `shared_on = ["id", ...]`, at the top of the company's `connectors.toml`. Share moves a company
  connector to the globe and switches it on here; it refuses an id the globe already has.
  `worker::usable_connectors(company)` is the company's own plus the globe's switched on (the
  company's winning on the same id); a bot still gets only those listed in its `fox.toml`
  `connectors`, with its `[connector_access]`, and gives them out on a bot page's
  Connectors tab. Switching one off here takes it from the bots' next sessions. No key is
  written: a server reads its keys from the shell (`bearer_env`, `header_env`, `env` name
  variables) or signs in through the agent.
- **Add MCP server** opens a card with the custom server form (a name, and a command or an
  https:// URL) and the built-in list. Probes: `connectors-add-mcp`, `connectors-share-N`,
  `connectors-remove-N`, `connectors-shared-N`.
- The page never reads a file while drawing: `Shell::load_connectors` reads the connectors
  files off the UI thread when the page opens (also on switching to Companies
  or to another company) and on every refresh while it is shown, which follows each change made
  on it. Until the first read lands the cards say Loading….

### Keyboard

- ⌘T: a new terminal for the selected row (you or a fox).
- ⌘⌥T: start the default agent, which is the last one started from the menu (this run only), else
  the best recommended installed one (`catalog::default_agent`).
- ⌘W: close the current tab.
- ⌘1–⌘8: switch to that tab. ⌘9 switches to the last tab.
- ⌥⌘F: find a company in the rail.
- ⌘K: in Companies mode, search inside the company; in Code, the + menu's search. ⌘F and ⇧⌘F
  search Code's files panel, and in Companies open the same company search (see "Menu items keep
  the mode").
- ⌥⌘N: New globe. ⌥⌘1–⌥⌘9: switch to that globe (in folder order). ⇧⌘N is already New project
  and ⌃⌘1–3 switch modes, so globes use ⌥⌘. The bindings are in `app_menu.rs`.
- ⌘O: Open a folder, ⇧⌘G: Clone from a git repo. In Companies mode they add the project where you
  are (the sidebar's Projects "+" menu); in Code mode they are Code's Open a folder and Clone from GitHub.
  The same menu's Import existing projects… (and `loomfox import folders|orca|claude-code|cursor`)
  links many at once (`loomfox_core::import`); the other app is only read (Orca's database from a
  copy). Sessions it brings wait in the project's `imported.toml` as Idle rows under You in Code
  mode, and resume with the agent's own flag only when clicked; they never go through recovery.

These work with a terminal focused: the terminal passes ⌘-keys it doesn't use on to the app.

## Run

```sh
cargo run -p loomfox-app      # opens the window (macOS)
cargo test                    # core, agents and term unit tests
cargo clippy --workspace --all-targets
```

The app reads `~/loomfox`. Set `LOOMFOX_ROOT=/some/folder` to point it elsewhere.

You can check the layout without Screen Recording permission. This renders the window offscreen
through GPUI's test-support, saves a PNG and quits:

```sh
LOOMFOX_SCREENSHOT=/tmp/loomfox.png cargo run -p loomfox-app --features screenshot
# Also type into the active tab first; each \n is Enter:
LOOMFOX_SCREENSHOT=/tmp/loomfox.png LOOMFOX_SCREENSHOT_TYPE='ls\necho loomfox\n' \
  cargo run -p loomfox-app --features screenshot
```

The screenshot run also understands these variables:

- `LOOMFOX_SCREENSHOT_OPEN_ALL=1` opens a shell in every row.
- `LOOMFOX_SCREENSHOT_NEEDS=<fox or branch text>` runs the real `loomfox hook --status needs_you` against
  that row's first tab.
- `LOOMFOX_SCREENSHOT_SELECT=<fox or branch text>` selects a row.
- `LOOMFOX_SCREENSHOT_MERGE=<fox or branch text>` opens that task row's Merge… form, as its menu
  does: its commits, files and every line of the merge it binds.
- `LOOMFOX_SCREENSHOT_ADD_FOX=<fox>` adds that fox to the selected project.
- `LOOMFOX_SCREENSHOT_NEW_FOX=1` opens New fox, and `LOOMFOX_SCREENSHOT_REPORTS=1` also opens its
  Reports to menu. Any other value creates a fox of that name through the dialog, with role
  "tester", the first skill ticked and "Add to {project}" on.
- `LOOMFOX_SCREENSHOT_HIRE=1` opens Settings › Hire a bot filled in (name, role, both
  documents, three skills, three connectors and a budget).
- `LOOMFOX_SCREENSHOT_NEW_TASK_FOR=<fox id>` opens New task for that bot, as its menu does
  (only Project and the task are asked). `LOOMFOX_SCREENSHOT_WORKER=<fox id>` opens its page;
  `<fox id>:<section>` (`fern:Browser`, `fern:Skills`) opens the tab an old Settings section
  moved to.
- `LOOMFOX_SCREENSHOT_SCROLL=<points>` scrolls the Settings page down that far, and
  `LOOMFOX_SCREENSHOT_SIZE=1440x1010` sets the window's size (the screen caps its height).
- `LOOMFOX_SCREENSHOT_MAIL_WAITS=<n>` shows n messages waiting for what is typed in the shown
  terminal.
- `LOOMFOX_SCREENSHOT_KEYS=cmd-t,cmd-alt-t` presses those keys with the terminal focused, then
  prints the tab list.
- `LOOMFOX_SCREENSHOT_MENU=1` opens the + menu. Any other value is typed into its search.
- `LOOMFOX_SCREENSHOT_FIND_COMPANY=1` opens Find a company in the rail. Any other value is typed
  into it.
- `LOOMFOX_SCREENSHOT_COMPANY_FIND=<text>` switches to Companies and opens ⌘K's search with that
  text typed (`1`: empty).
  `LOOMFOX_SCREENSHOT_SUBMENU=<agent id>` also opens that agent's submenu.
- `LOOMFOX_SCREENSHOT_AGENTS=1` opens Agent settings.
- `LOOMFOX_SCREENSHOT_SETUP=project:<n>` opens Settings › the company's nth project (0 first).
- `LOOMFOX_SCREENSHOT_SETUP=phone` opens setup at its phone step ("Choose how your phone reaches
  Loomfox."); its cards are `setup-phone-0|1|2` (Cloud, this computer, not now) and its
  button `setup-continue`.
- `LOOMFOX_SCREENSHOT_HELPER=none|installed|tailscale-running|tailscale-missing|tailscale-stopped|off|not-running|failed|installing`
  stands in for the phone helper in the setup step and Settings › Computers & phones: no service
  manager (launchctl, schtasks, systemctl) and no `tailscale` is ever run. `failed` makes Install
  fail with a sample reason; `installing` keeps Install waiting. Controls: `helper-install`, `helper-repair`,
  `helper-switch`, `helper-uninstall`, `helper-uninstall-yes`, `helper-uninstall-keep`,
  `helper-get-tailscale`.
- `LOOMFOX_SCREENSHOT_SETUP=connectors` opens Settings › Connectors; `connectors:agents` its
  Your agents tab. `LOOMFOX_SCREENSHOT_RIGHT_TAB=4` opens the MCP servers tab. Their controls are
  named `mcp-…` (panel: `mcp-add`, `mcp-menu-paste|accounts|import`, `mcp-import-<n>`,
  `mcp-import-go`, `mcp-pane-back`, `mcp-search`, `mcp-filter-…`, `mcp-row-<row>`,
  `mcp-more-<row>`, `mcp-turn-off-<row>`, `mcp-details-…`, `mcp-kept-env-<n>`,
  `mcp-signin-<row>`, `mcp-why-<row>`, `mcp-restart`, `mcp-restart-now`, `mcp-later`…) and `conn-agents-…` (Settings). Point
  `LOOMFOX_AGENT_PATH` at stub `claude` / `codex` scripts that answer `mcp list`, `mcp add`
  and `mcp login`, with a scratch `HOME` holding the `.claude.json` to read.
- `LOOMFOX_SCREENSHOT_SKILLS=<fox id>` opens that fox's Skills & memories sheet (`ss-…` names).
- `LOOMFOX_SCREENSHOT_OPEN=<path>` opens a file as Files does.
- `LOOMFOX_SCREENSHOT_PAGE=<page>` opens a Companies page: `inbox` (Needs you; `inbox:<row>` selects the nth row, 0 first, `inbox:history` opens History, and `LOOMFOX_SCREENSHOT_COMPOSE` types into the selected question's answer box), `approval:<n>` (approval n’s page), `workers`, `org`, `workflows`,
  `designs` (needs `LOOMFOX_DESIGNS=1`), `design:<id>[:<page>]` (that design, on that page),
  `new-design` (New design, prompt first), with `LOOMFOX_SCREENSHOT_COMPOSE` typed into the
  prompt box and `LOOMFOX_SCREENSHOT_DS=scope|count|bot|project` opening that menu or `send`
  sending it (with `LOOMFOX_HOST_DIR` named, it really goes to the bot: point
  `LOOMFOX_AGENT_PATH` at a stub agent that runs `loomfox design draw` and `save`),
  `skills`, `connectors`, `spend`, `storefront`, `discovery`, `activity`, `archived`, `tasks[:<spec>]` (the Tasks page; the spec is comma-separated `list`, `bot`, `project`, `goal`, `mine`, `needs`, `hidden`, `done`, `project=<id>`, `bot=<id>`, `pick=<id>`, `focus=<id>`), `task:<id>`, `task-activity:<id>`, `task-related:<id>`, `task-browser:<id>` (that tab), or `project:<n>` (the
  nth shown project's page, 0 first; `project:<n>:bots` opens its Bots tab, likewise `tasks`,
  `runs` and `spend`), `channel:<name>`, `notes`, `direct:<worker id>`, `new-channel` (Home
  with the New channel dialog open) or `new-company[:<name>]` (New company, the name typed in;
  its steps' names are `nc-…`, Create is `nc-next` on the Review step). `LOOMFOX_SCREENSHOT_COMPOSE=<text>` types into a channel's,
  your notes' or a DM's box first, so `@` or `/` opens its picker. After the clicks,
  `LOOMFOX_SCREENSHOT_WAKING=piper,wren:thinking` shows those bots woken in the open channel or
  thread (starting up, or thinking for 12s; `reed:6` reads dispatch run 6 and its live session,
  for Working with Stop) and `LOOMFOX_SCREENSHOT_PENDING=<text>` your post
  sending there (`!<text>`: not sent); neither runs or posts anything.
  `LOOMFOX_SCREENSHOT_DM_BUSY=1` shows the open DM's answer on its way (12s), with Stop and
  its Esc hint; nothing runs.
  `LOOMFOX_SCREENSHOT_TASK_SENT=<sending|queued|draft|asks|woken|typed|held>:<epoch>` shows the shown task's chat as
  after Send to its bot at that time; the row under your message follows its session's own
  signals (`typed`) and writes nothing.
  `LOOMFOX_SCREENSHOT_COMPOSER=<text>` types that text into the box of the page shown (a task's chat,
  a DM, a channel or the notes) and `LOOMFOX_SCREENSHOT_COMPOSER_FILES=<paths>` holds those files there, as
  + would (`..._TASK_FILES` is the same). Nothing is sent.
  `LOOMFOX_SCREENSHOT_LOAD_DELAY=<ms>` holds a channel's read back to show its loading rows.
  `LOOMFOX_SCREENSHOT_THREAD=<post id>` opens that post's thread beside the channel.
  `LOOMFOX_SCREENSHOT_CHAT_BOTTOM=1`
  closes the channel's side panel and scrolls its stream to the bottom before the clicks
  (`=after`: after them). `skills:check` opens Skills and runs
  Check for updates, `skill:<name>` opens a skill's page, and `skill-add` opens Add skill
  (`skill-add:<query>` searches skills.sh for the query). `workflow:<id>` opens a saved workflow's page (read-only until Edit steps),
  and `workflow-status:<id>` opens Workflows with that workflow's latest run in the side panel. `hire` opens Hire a bot (its dialog opens by itself, as on every
  hire); `hire-goal:<template id>` opens the dialog with that template picked,
  `hire-face:<template id>` goes on to Make it yours, and `hire-page:<template id>` fills the
  page from the template. On `org`, `org-node-<n>` selects the nth bot for the side panel,
  and `org-answer-<n>` opens the answer box on its nth live task.
- `LOOMFOX_SCREENSHOT_NEW_TAB=browser|markdown|mobile` opens that tab kind.
- `LOOMFOX_SCREENSHOT_BROWSER=1` listens for `loomfox browser` steps as the app does (point
  `LOOMFOX_HOST_DIR` at a scratch folder), so a stub agent's steps open its Browser tab.
- `LOOMFOX_SCREENSHOT_SIM_FAKE=1` gives Mobile tabs a made-up simulator (four iPhones and an
  iPad, a plain screen); `noidb` leaves idb out, `android` adds an emulator.
- `LOOMFOX_SCREENSHOT_SIM_BOT=fern|boot|allow|tap 120 400|take` has that bot take simulator
  steps for its task through the bridge (`allow` answers its approval for the task, `take`
  takes over).
- `LOOMFOX_SCREENSHOT_DEVICE=<text>` picks the first simulator whose name contains `text` in the
  Mobile tab, then waits `LOOMFOX_SCREENSHOT_DEVICE_WAIT` ms (30000) for it to boot.
- `LOOMFOX_SCREENSHOT_CLICKS=<steps>` clicks with real mouse events, run through the window's
  normal event dispatch (hit testing, occlusion, click-outside), after the other variables.
  Steps are separated by `;`:
  - an element name, clicked at its center (`name>` clicks its right end, `name+x:y` an offset
    from its top left);
  - `@x:y` for a window position;
  - `wait:ms`;
  - `key:enter` presses a key where focus is (`shift-enter`, `escape`, gpui's syntax);
  - `list:prefix` prints the element names;
  - `absent:prefix` fails the run if an element so named has been drawn since launch (names
    stay once drawn, so check before going where they are);
  - `state` prints what is open (`co_page=` is the Companies page, `bots=` the Bots page's
    filter, grouping and search, `bot_tab=`, `bot_dirty=` and `bot_leave=` the bot page's
    tab, unsaved changes and leave question, `ch_thread=` the channel thread open and
    `portrait_open=` the bot page's portrait picker, `clipboard=` the text on the clipboard);
  - `expect:text` fails the run (exit code 2) unless the state contains `text`.

  Names come from `src/probe.rs`. They include `plus`, `menu-row-N`, `menu-quick-N`,
  `submenu-row-N`, `settings-{agent}-N`, `dropdown-item-N`, `row-{fox|you}`, `tab-N-M`,
  `action-{label}`, and `nf-section-N`, `nf-pair2-N`, `nf-skill-N` and `nf-footer-N` in New fox.
  For globes: `globe-button`, `globe-row-N`, `globe-new` and `globe-finder` in the switcher;
  `ng-name`, `ng-hue-N`, `ng-contents-N`, `ng-continue`, `ng-create`, `ng-back`, `ng-cancel`,
  `ng-start-company`, `ng-open-project` and `ng-done` in New globe; `setup-you-hue-N` and
  `setup-globe-name` in setup's first step; `company-search` and `company-find-row-N` for the
  rail's company search (`state` prints `company_search=` as `row:"query"`, or `closed`). `co-search`,
  `co-search-row-N`, `co-search-filter-{all|tasks|bots|messages|files|pages}`, `co-search-open`,
  `co-search-reply`, `co-search-give`, `co-search-give-row` and
  `co-search-go-{inbox|home|bots}` for ⌘K's search inside a company; on Bots (`workers`),
  `bots-chip-N`, `bots-search`, `bots-group`, `bots-row-N`, `bots-message-N`, `bots-assign-N`,
  `bots-more-N`, `bots-raise-N`, `bots-set-role-N`, `bots-task-N`, `bots-task-assign-N`, `bots-hire`
  and `bots-org` (`state` prints
  `company_find=` as `Filter:row:"query":rows`, or `closed`). `state` prints `globe=`, `globe_menu=` and
  `new_globe=` (the step, or None).
- `LOOMFOX_SCREENSHOT_NEW_GLOBE=<name>` opens New globe with that name typed in.

`LOOMFOX_AGENT_PATH=<dirs>`, for tests and screenshots, replaces the login shell's PATH for agent
detection. Agent tabs also put it at the front of their PATH, so stub agents start instead of the
real ones.

Point `LOOMFOX_ROOT` at a scratch folder for these checks: opening tabs writes session files.

The screenshot build has no real window, so a Browser tab there shows "Couldn't embed a web
view". To check pages, run the normal build with `LOOMFOX_OPEN_URL=<url>` (opens a Browser tab
on start) and `LOOMFOX_LOG_PAGES=1` (prints where the web view was placed and each page's
address and title).

Design canvas (an open design's page, behind `LOOMFOX_DESIGNS=1` like the rest of Designs): one
wry web view showing an editor page served from the `loomfox-design` custom protocol
(`app/src/shell/organisms/design_canvas/`), with the shown page's ready versions in iframes
sandboxed with `allow-same-origin` only (no scripts). The protocol serves only those versions,
as `design::read_html` cleans them (`text/html; charset=utf-8` under a strict CSP), and their own
plain assets (`design::read_asset`), each at an address naming its content digest
(`design::content_digest`, HTML and assets) and only while the content is still that; every
other path is refused. Use from the canvas takes the digest that was served to the frame: content
that changed since is refused with "changed since you looked" and the frame loads it again. The editor reads the frames'
DOM and hit-tests clicks itself through a transparent layer over each frame: WebKit doesn't run
listeners the parent attaches inside a frame that may not run scripts. What the page says reaches
the app over IPC as typed JSON (`design_canvas::parse_message`: one kind each, unknown fields
refused, the load's number, frames, layers and comments the shown page has). The shell checks
each again against the design as shown before acting (`pages/designs/canvas.rs`); messages never
name a design or page. The canvas pans (two-finger scroll, space or middle-button drag, or a drag
with the hand tool, H; V selects) and zooms toward the pointer from 10% to 800% (pinch,
⌘/Ctrl+scroll, ⌘+ ⌘− ⌘0, ⇧1 to fit, ⇧2 to the selection, and the control at the bottom right).
Each design page's view is kept in the app's state folder (`design-views.json`, at most 500
pages); a page with none fits once its frames load. Properties grows the web view over the
Comments panel and the prompt box under the canvas while its card is open. Debug builds only:
`LOOMFOX_DEV_DESIGN_STEPS=<file>` drives it without real input, and its window then doesn't take
focus: each time the file appears it is read and removed; `@design ID` opens that design of the
current company in Companies, `@page ID` one of its pages, `@thread ID` opens a comment's thread,
`@export on|off` opens or closes the Export menu, `@use off` closes Use's confirm,
`@overlay on|off` opens or closes the shortcuts sheet, and anything else runs as JavaScript in
the canvas's editor page (its result is printed to stderr).

`LOOMFOX_RENDER_STATS=1` counts how often each view renders and prints the rates to stderr
(`loomfox: renders/s over 1.0s Shell=12.0 TerminalView=3.0`), at most once a second and only
while something draws. The Shell is never cached, so every frame renders it: its count is the
frame count. Use it to find input that redraws the window without changing anything on screen.
Off, it costs one atomic load per render.

Code mode's tabs (terminal, file, Markdown, diff, Browser and Mobile) and the Files panel are
cached views (`AnyView::cached`): a frame reuses what they drew last unless they were notified,
their bounds changed or the window was refreshed. So a terminal printing in one pane doesn't
render the other panes or Files again. A Browser tab's native page is placed from its canvas's
paint, which runs again whenever the tab's bounds change; a page the Shell lets show again after
a menu or dialog, a new Code chrome, or new recent addresses on a blank page draw the tab uncached
for that frame, and an embed failure found while painting comes back through the page's poll. A
Mobile tab notifies on each new screen picture, and checks its steps' times ("now", "2m") on a
timer. Anything that changes what a cached
view shows must reach it as a notify on that view (or on a view it renders as a child); a model it
only reads, a value pushed in without `cx.notify()`, a file it checks while drawing, or a rem size
change that keeps its bounds leaves it stale. A notify sent while the window draws (from a prepaint
callback, say) schedules nothing, so defer it with `cx.defer`; a value the Shell hands over while
it draws (Files' row, a file tab's git letter) draws that view uncached for the frame instead. A
cached view is also laid out on its own in its bounds, so its root needs a full size.
`app/src/shell/cached_views.rs` and the terminal view's tests cover these.

### Hot reload

```sh
cargo binstall dioxus-cli@0.7.10 -y   # once; or: cargo install dioxus-cli --version 0.7.10 --locked
scripts/dev-hot.sh                    # --real-data to use your real Loomfox folder
```

This runs `dx serve --hot-patch` on a debug build with the `hot-reload` feature (GPUI's
Subsecond hot patching). The first build takes about two minutes. After that, save a file and
the running window redraws with the change in about 10 s, keeping its state; the log shows
"GPUI hot reload applied". The script calls `~/.cargo/bin/dx`, since Homebrew's `dx` is Deno's.
dx must be 0.7.10, the version of the `subsecond` crate GPUI pins: ignore its "new dx version"
notice (`dx self-update` would break the match).

- **Patched**: a view's `render` (`Render`, `RenderOnce`) and everything it calls.
- **Not patched**: custom `Element` code (`request_layout`, `prepaint`, `paint`), `main` and
  setup that already ran, struct layouts and new fields, and `locales/*.yml` (compiled in by a
  macro). Statics such as a `OnceLock` read from patched code can come back empty: the headline
  font, picked once at start, falls back from Georgia to Inter until a restart. Press `r` in dx
  (or rerun the script) for a full rebuild.
- **Only the app crate**: hyuskui's atoms (`app/src/ui`) patch, as they live in it. Saving a
  change in another workspace crate (seen with `loomfox-core`) makes dx fail with
  "Build failed: Missing rustc args for replay: 'loomfox'", and every later patch fails the same
  way, even after you undo it. Restart the script after editing those crates.
- **Debug only**: GPUI turns hot reloading on only with debug assertions, so a release build
  never has it, even with the feature on. Default builds don't link `subsecond` at all.
- **Dev data**: by default the app uses `~/.loomfox-dev` (`LOOMFOX_DEV_DIR`) for
  `LOOMFOX_ROOT`, `LOOMFOX_STATE_DIR` and `LOOMFOX_HOST_DIR`, so it never touches your Loomfox
  folder or the installed app's session host. The script stops the dev session host when dx exits.
- dx builds into `$CARGO_TARGET_DIR/dx/loomfox-app/debug/macos/LoomfoxApp.app`.

### Build notes

- `gpui_platform` is built with two features:
  - `font-kit`: without it, gpui_macos falls back to a no-op text system and draws no text at all.
  - `runtime_shaders`: compiles the Metal shaders when the app starts. Building then doesn't need
    Xcode's Metal Toolchain, a separate download (`xcodebuild -downloadComponent MetalToolchain`).
    Once that toolchain is installed, you can drop the feature to precompile the shaders.
- The workspace mirrors Zed's `[patch.crates-io]` entries (async-task, async-process, calloop) so
  the GPUI git dependencies resolve.
- The hyuskui components came from the hyuskui repo's CLI (`crates/hyuskui`, 0.0.7). The installed
  `cargo-hyuskui` (0.1.0) ships an older registry without `scroll-area`. `theme.rs` is the registry
  version with the dark palette edited.

## Stubbed and known gaps

- **Designs**: the Designs page is hidden unless `LOOMFOX_DESIGNS=1` is set (no sidebar row,
  no ⌘K entry, nothing read, a saved Designs page opens Home) until it has been tried. With it
  on, Designs (after Workflows) is a grid of the company's designs
  read through `DesignView` (`app/src/data.rs`): status, pages, versions, open comments, who
  drew it (from `version.toml`: the plain name, a person as "Someone in Terminal" and never
  "You", with a tooltip saying Loomfox can't confirm it; the CLI and JSON still say
  "(unverified)" and `verified: false`), search, project
  and status filters, and New design: prompt first ("What should we design?", the box with a
  project, versions and bot chip). Send makes an "Untitled design" for that project (the bot
  names it with `loomfox design rename`) and opens it. An open design has the same box under
  its versions, with a scope chip on a design with pages (This page, All N pages, Choose
  pages). The bot chip lists hired bots and defaults to the one last asked in the company,
  else one whose role says design, else the project's lead, else the first. Sending keeps the
  ask in the design's records and sends it as your DM to the bot through
  `actions::dm_keyed` (the same keep-then-`dm_wake` path as any DM), off the UI thread. What
  came of each ask shows from `design::asking`: "Fern is drawing" on the page row, a line above
  the versions, versions being drawn as a dashed skeleton with an orange bar, a waiting column
  per version still to come, versions as they are saved (the normal reload; no restart), and a
  stopped or not-started line with Retry, which asks again for what is missing (one ask per
  shortfall, pages short by the same number together). A version left drawing by an ask that
  ended shows "Stopped without saving". Asks show in Comments as yours. The default bot skips
  paused ones; choosing one says it couldn't start. Known gaps: two asks going on one page at
  once both count the versions saved since each was made, so the later one can read as done
  early, with no Retry; the 15 minute quiet cap is fixed; the bot gets only your words and the
  ids (no brand colours or type); there is no @-naming a bot in the box. The chip menus' click
  test needs the `screenshot` feature (menu rows are found by where they were drawn), so CI
  doesn't run it.
  An open design lists its pages on the left, the selected page's versions on the canvas (below)
  and its open comments on the right. Clicking a part of a version selects it (outline, size,
  a toolbar with Comment and Properties, and a box: "Ask Fern about this button"); clicking a
  version's name selects the whole version. The box sends an ask about that version and layer
  (`records::About`) for one new version of the page, to the bot whose ask drew it (else the
  box's bot), and "Fern is drawing a new version from this" marks the layer while it is going.
  Comments on a layer show as numbered pins that follow the canvas; a pin opens its thread,
  which is lit in the panel too; a selected layer is where the panel's comment box posts.
  Properties shows the layer's path and its Text, Size, Layout and Appearance values, read
  from the version's computed styles; it changes nothing (hand editing is a later step). Tests
  and a web view that couldn't be made show a read-only outline of the layers
  (`design::layers`) instead. Cards show a placeholder strip, not a thumbnail. Import and
  Export sit in its header (`designs/transfer.rs`, over `design::transfer`): Export lists the
  shown page's ready versions with the first ticked; one ticked saves a self-contained
  `.html`, several a `.zip` of them, and Save the design file a zip of every ready version.
  Import picks an HTML file or a PNG, JPEG, GIF, WebP or SVG and saves it as the shown page's
  next version, naming any `assets/` files its page uses that didn't come with it. File work
  runs off the UI thread and a line under the header says what it did. PNG/JPG/SVG/PDF
  formats, sizes, Copy as image, Copy link and the Figma and web page imports are not built
  yet. Not built yet either: editing by hand, adding pages, Compare. Probes: `ds-new`,
  `ds-empty`, `ds-search`, `ds-project-N`, `ds-status-N`, `ds-no-match`, `ds-card-N`,
  `ds-back`, `ds-gone`, `ds-name`, `ds-page-N`, `ds-versions`, `ds-version-N`,
  `ds-page-empty`, `ds-no-comments`, `ds-comment-N`, `ds-pin-N` (a thread's pin number), `ds-asked-N`, `ds-ask`, `ds-ask-title`,
  `ds-ask-line`, `ds-ask-error`, `ds-send`, `ds-project`, `ds-scope`, `ds-count`, `ds-bot`,
  `ds-ask-note`, `ds-retry`, `ds-waiting-N`, `ds-import`, `ds-export`,
  `ds-export-version-N`, `ds-export-go`, `ds-export-design`, `ds-export-none`,
  `ds-transfer-note`. Tests swap the wake for `prompt::DELIVER`.
- **Who started the session host**: on macOS and Linux a release host vouches only with its
  starter's one-time ticket (`loomfox_core::host_start`, `client::start_host`) and a living parent
  that runs the same file. A ticket is issued only when the starter may start a vouching host
  (`platform::may_start_vouching`): no session host is among its parents or its session leader's;
  it is the app (`platform::runs_the_app`: it runs the app's own file and not one of the helper
  subcommands in `HELPER_COMMANDS`: `hook`, `shim`, `which-real`, `hook-settings`), or it was
  started from a terminal, a login or the app with no process cut loose on the way
  (`platform::anchored`, `platform::cut_loose`), every parent read; and the state folder is the
  one the system names. The command line also needs no `LOOMFOX_` variable set. A host the command
  line starts with a ticket runs with a cleared environment: the system's home, a standard `PATH`,
  the user, the language and the temporary folder. The host checks the same rule on its parent
  (`proven()`) before the ticket counts. Debug builds don't ask for the terminal or the variables
  (tests). A Cloud computer's host (`loomfox-machine`) is started with no ticket and on a host
  folder apart from the state folder, so it doesn't vouch; its state folder is the one the
  supervisor names in `/etc/loomfox-state-dir`.
- **Who wrote what**: records Loomfox vouches for (your posts, its notes, folder grants) live in
  its state folder, which bots don't work in. The folder-trust ledger (`folder-trust.json`, what
  Loomfox wrote into `~/.claude.json`) is in the company folder. A bot is shown by the name its
  own `fox.toml` gives (`fox::shown_among`): an id no bot has shows as "Unknown bot", and a name
  that reads as a reserved one or as another bot's as "Unverified note". The company a session
  record, channel or approval belongs to comes from the fixed layout (`provenance`), never from
  a search up the folders for a `company.toml`.
- **Who runs a command**: `loomfox` asks the session host which session it runs in (`WHOAMI`):
  the host finds the caller's process id from the socket (`LOCAL_PEERPID`, `SO_PEERCRED`,
  `SIO_AF_UNIX_GETPEERPID`) and walks its parents (and its setsid leader) to the nearest live
  session. `LOOMFOX_SESSION`, `LOOMFOX_FOX`, `LOOMFOX_TASK` and `LOOMFOX_HOST_DIR` never add
  trust: a process with a session host among its parents (`platform::under_a_session_host`, from
  the kernel's `KERN_PROC_PID` and `KERN_PROCARGS2` on macOS, `/proc` on Linux) is in a session
  whatever its environment says, an unknown caller if the host can't place it; so is one whose
  parents can't all be read (Windows, where neither is read, so the command line there is never
  you), or one whose `LOOMFOX_SESSION` or `LOOMFOX_FOX` says it is in a session no host places. A
  session's bot is the one it was started as (`meta.fox`); a session another session started
  with no bot, or a shell tab, is unknown, never you. Outside every session the command line is
  you, but decides nothing itself: approve, request changes, decline, retry, snooze, project
  trust (and `project create --trust-hooks`), land on main, reporting lines, budgets, souls and
  `worker create --trust-folders` are asked in the app (`approval::ask`, see "Asks from the
  command line" under Needs you) and done only when you say yes there; `worker create` files a
  hire; revoking folder access needs no yes. From a bot's session, a shell tab, a caller whose
  `LOOMFOX_SESSION` or `LOOMFOX_FOX` says it is in a session, or one that can't be placed, they
  are refused (exit 3) and nothing is asked. On Windows a caller no host places and no variable
  puts in a session may ask too (it is never you there); a command a bot asks to run, and a git
  or macOS block, are answered on their own page only. What it posts, sends and replies as you
  there is yours "from Terminal": the post or message carries `origin = "terminal"`
  (`activity::set_you_at_terminal`, set by the command line only when it is outside every
  session), and the session host keeps it (`KEEP` with no session to place the caller in,
  `keep::keep_terminal`) only when the kernel says the caller has no session host among its
  parents (`platform::under_a_session_host_of`, on the socket's peer pid), the host counts it as
  `Caller::Outside` (`server::caller`, `platform::anchored`), and it is kept as you with that
  origin, in a company's channel or mail. It shows as "You, from Terminal", never as plain
  you, and a copy written into the file is unverified. A message from there reads as yours but
  gets nothing only the app's do (`Mail::is_yours_from_app`): it stops no turn (`--interrupt` is
  dropped), answers none of your conversations (`about`), and waits its turn behind other mail;
  the host refuses to keep one that says otherwise. A hire filed there names
  `approval::YOU_FROM_TERMINAL` ("You, from Terminal") as its asker, and the host keeps that
  asker only for a pending hire with no record yet (`approval::keep_terminal_request`). With no session host running (the app
  closed), nothing can keep it, so it is unverified. A process whose parent ended is still placed
  by its session leader's parents. The command line asks only the outermost session host among its
  own parents (else its session leader's), and only when the socket's peer pid is that very
  process and it runs one of Loomfox's own program files as `session-host`
  (`platform::vouching_host_of`, `platform::loomfox_programs`: the command line's own file, the
  command line and app next to it, the app of its bundle, `/Applications/Loomfox.app`). A parent
  that can't be read on the way fails closed. Program identity is `platform::runs_file`: it
  compares the file the kernel holds for the process (`platform::exe_identity`: `/proc/<pid>/exe`
  itself on Linux; on macOS the vnode of the mapped region named by `proc_pidpath`, from
  `PROC_PIDREGIONPATHINFO`) with the program file on disk, never a path string. Whether a process
  is inside a host at all counts broadly (the file or the first argument may say so).
  `session-host` starts only where the kernel says no session host is above it, and refuses where
  that can't be told. A release host vouches (keeps what sessions write, writes Loomfox's notes)
  only on the app's own state folder and only when a Loomfox program started it on purpose
  (`loomfox_host::may_serve`), and a host that doesn't vouch keeps nothing. The state folder is
  `platform::trusted_state_dir()`: `LOOMFOX_STATE_DIR`, else `state_dir()` (from `HOME`), in every
  build. Release builds resolve it once to its real path and use it for every record, the trusted
  repositories, the wrappers, the phone bridge and the host's own folder. A release host vouches
  only when that folder is the one the system names (`platform::is_system_state_dir`): the folder
  root names in `/etc/loomfox-state-dir` while that file and its folder are root's alone (Cloud
  computers; the supervisor `loomfox-machine` writes it), else the one in your home as the
  system's password database gives it. A host on any other folder (an isolated test run) serves
  but vouches for nothing. On purpose means: the starter (`client::start_host`, which the app, its
  helper and the command line use) issues a one-time ticket (`host_start::issue`: its SHA-256
  digest is a file under `host-start/` in the state folder) and hands the ticket on the host's
  standard input (`LOOMFOX_HOST_TICKET`); the host redeems it at once (`host_start::redeem`: the
  file is removed as it is checked, and one older than a minute never counts) and checks that its
  parent still runs and runs this very file (see "Who started the session host"). A host with no
  ticket that counts serves but never vouches, and says why in `host.log`. Debug builds issue no
  ticket and always vouch, unless `LOOMFOX_RELEASE_RULES` is set (`loomfox_host::release_rules`),
  which tests use to run the release rules on a folder of their own. In release builds the process
  that started the host is not the app by that alone (`server::is_the_app`): only a process running
  one of the app's own files is (next to the host, in its bundle, or `/Applications/Loomfox.app`).
  One seen doing so stays the app only while the kernel still holds that same file for it
  (`server::runs_the_app`, keyed by pid, start time and exe identity), so an update that moves the
  file changes nothing, and a process that runs another program is no longer the app. A process
  running a helper subcommand never is. A bot's channel post counts as its own only when the host
  keeps it (`KEEP`, `keep.rs`): the post's `by` must be the session's own bot or run. An unverified
  post keeps what it claims in `claimed_by`, used only to end that run's "working". A caller outside
  every session (`server::caller`) counts as a terminal of yours (`Caller::Outside`) only when its
  whole chain is anchored (`platform::anchored`): going up from it, and from its session leader, a
  process that starts terminals comes before any process whose parent is the system's first
  process. That process is another user's (root's `login`, `sshd`), the app, or a terminal program
  on a system path (`TERMINALS`). The app is `Caller::Outside { app: true }`. Otherwise the
  caller is unknown, and `KEEP` from it is refused. An agent whose sandbox blocks local sockets
  (macOS Seatbelt with network denied) can't ask the host, so it is an unknown caller; Loomfox
  sets no Codex sandbox flags. `agent send`, `agent keys` and `agent kill` from a bot's session
  touch only sessions of its own bot or ones its session started; a session of yours, another of
  yours; a shell tab, only ones it started. The session host holds every
  caller to the same, whatever it sends (`server::caller` and `may_touch` on `TAKE`, `INPUT`,
  `INJECT` and `KILL`): a caller it can't place (under some session host but in none of its
  sessions, or a chain that can't be read) is refused, and a program in a session never counts
  as a person typing, so its input never answers a trust prompt (refused while one waits). Nor
  does a terminal of yours (`Caller::Outside { app: false }`): it touches any session, but its
  `INPUT` and `INJECT` are refused while the session waits on you (its trust prompt, or Needs
  you in its session file: a permission or a choice its agent asks, from its hooks or the
  host's reading of its screen), so only the app answers those. A session started by another than its own bot (a
  bot's session waking another bot, `spawned_by.fox` not its `fox`) is lent: it touches only
  itself and sessions it started, and no session of that bot touches it as its own (`may_touch`
  in the host and in `agent send`, `agent keys`, `agent kill`). Lending carries down: when a lent
  or unknown session starts another, the host writes `lent: true` into the child's `spawned_by`
  (`server::as_started_by`), and `server::lent` and the command line's `approval::lent` honour
  it. A spawn whose description is missing or isn't one gets an empty one, so who started it is
  always said. From
  inside a session, or from a caller the host can't place, `SPAWN` is refused: a session starts
  a run with `WAKE` (`client::wake`, `summon::run_wake`), and the host builds it from the
  company's own settings (`resume_for_mail` for mail to a bot whose session waits, `step` for
  the next workflow step after the caller's run, `launch` for `agent launch`, through
  `agent_launch::launch`, which the command line also calls outside every session). Such a run
  is marked `spawned_by` with the calling session and `built = true` (not `built` when the
  caller named another agent than the bot's own, `chosen_agent`), starts with its parent's
  `SHELL` and `LOOMFOX_AGENT_PATH`, and is `fenced` (`server::fenced_for`: every run a session
  asks for, and every one from a sandboxed process, `platform::is_sandboxed`). A lent session
  counts as its bot (`keep::own_author`, `approval::placed`) only when the host built it
  (`server::as_its_bot`); for what it may touch it stays lent, and a built run of another bot
  takes no typing (`TAKE`, `INPUT`, `INJECT`) from the session that asked for it
  (`server::built_for_another`). `ATTACH` (watching a session) is
  gated as typing is (`server::may_watch`): a session watches what it may type into, a caller
  the host can't place nothing; `agent read` and `agent wait` say so first (exit code 3). A
  session host from before `WAKE` says so in its welcome (`wake`), and the command line then
  starts runs the way it did before. Old sessions marked `spawned_by = { unknown = true }` stay no
  one's, nor any bot's they name. Your mention or untagged post wakes every bot it calls
  (`summon::answer_all`); a bot's mention is a message to the bot it calls, under the same
  rules as `send`, and mail to a bot whose session waits resumes it (`resume_for_mail`). A session host from before this change keeps no bot posts, so they show as
  unverified until it is replaced. The CLI's tests run
  their commands inside a test session host (`Env::in_session`, `Env::in_run`) and your
  decisions in a process standing in for the app (`Env::as_app`), so the suite fails when run
  from inside a Loomfox tab. Those tests run on Unix only.

- **Who wrote mail, task chat, activity and approvals**: each counts as written by who it names
  only with a record Loomfox kept when it wrote it (`kept.rs`: `kept/<kind>/` in the state
  folder, one file per mail id or approval, one log per folder for activity and task chat, each
  holding the item's digest). The app and the session host write records themselves; the command
  line asks the session host (`KEEP` with kind `mail`, `chat`, `activity` or `request`), which
  keeps an item only as its caller's session's own bot or run (a run number another run file
  has too is refused). Unverified mail from you reads as `Unverified note` (`from` becomes
  `loomfox:unverified`, and a reply to it is refused), from a bot as "Name (unverified)" with its
  handle kept so an answer goes back; an unregistered session's mail is always named as one. A
  chat line becomes `loomfox:unverified`; an activity line is no one's (`by` empty). The checks
  for something said once (an alert, a task that needs you) count kept lines and lines older
  than the first record (`kept::began`), so an update doesn't say them again and a bot's line
  can't hold one back. An approval's asker becomes `loomfox:unverified` (told nothing of your
  decision; an access request's card names the bot it lets in, `access.fox`). A decision counts only with a record of yours matching it and all it says yes to
  (`decision_digest`: what it asks and its body, a grant's task and whether a one-time grant
  was used, not bookkeeping; the app runs the browser and simulator gates, so it keeps `used`). One Loomfox kept the asking of
  but not that answer (a bot wrote it, or changed the request after you answered) waits for you
  again; one with no record at all (filed before this, or a file a bot made) reads as its file
  says but `verified` is false: `Approval::allows` is false, so it grants no browser step,
  simulator use or workflow step, and `take_up` won't carry it out. A decline needs no record,
  nor Loomfox closing a git request. Every edit (`edit_locked`) starts from the resolved values,
  so it never turns a bot's answer or asker into a kept one, and an answer put back forgets its
  record. Old mail, chat and activity read as unverified; old approvals keep their status and
  allow nothing, and one filed before records began names no one as its asker. Outside every
  session, the command line's messages and the approvals it files as you (a hire) are kept by
  the session host as yours (`keep::keep_terminal`, see "Who runs a command"); an approval your
  own agent session (no bot, not a shell tab, started by nothing else) files as you is kept as
  yours too. Each record counts once: a delivered message moved back to `new/`, in its box or
  another's, isn't delivered again (`kept::note_delivery`, a `take`/`back` log per company under
  `kept/delivered/`, so one put back after a failed hand-over still waits), and a kept
  chat line appended again is unverified. A bot whose hire Loomfox filed stays `pending` until you
  decide that hire (`kept::mark_hiring`, a mark per bot under `kept/hiring/` that only the
  app's decision clears; `Company::foxes`), whatever its `fox.toml` or the approval's file says,
  and your decline trashes it even with its `pending` line gone. A hire filed before this has no
  mark and reads as its `fox.toml` says. Nor does a bot join by making its own folder: a bot is
  hired only with a record of its folder as it is on disk (`kept::note_hired`, one file per bot
  folder under `kept/hired/<company key>/`, keyed by real path, inode and birth time but not the
  device number, which a disk may get anew when mounted again: `kept::hire_key`), kept when you hire it in the app (your yes on a
  hire, a bot you make, a fired bot you bring back) and dropped when it is fired. A record is
  bound to the plain folder in `foxes/` (`fox::fox_dir`) and to the id it was kept for. Firing
  keeps the moved folder's identity (`kept::note_fired`), and undo counts the bot hired only if
  that very folder comes back (`kept::brought_back_as_fired`). A declined hire loses its record
  before its folder moves. Records began
  once, at the first start of a vouching app, host or helper after this change (release
  builds; the app window in debug too; never a screenshot run), for every Loomfox folder the
  state folder serves at once (`LOOMFOX_ROOT` and `~/loomfox`: `kept::roots_served`,
  `kept::migrate_hired`, which records every bot hired then and writes `kept/hired/began`);
  from then on a bot folder with no record, or one put in a hired bot's place, waits as a hire
  whatever its `fox.toml` says (`fox::Hires::waits`, which `Company::foxes`, company leads and
  kickoff workers use), and the app files a hire for you to decide for it, asked by someone
  unverified (`approval::ask_unasked_hires`: not for a folder made in the last minute, whose
  own hire may not be filed yet, nor for a bot with a hire waiting or sent back for changes).
  A decision changed by a command-line edit afterwards waits for you again. A company or project
  folder moved or made again loses its records (its bots wait as hires again, each with a hire to
  decide). Debug builds take `LOOMFOX_KEPT_DIR`, so a test and the commands it runs read the same
  records.

- **See why and Plugins prompts**: the See why folder line and its refusals (`Scope::Listed`,
  untrusted folder, changed since asked), Install's two source lines and Add its servers to
  Codex's list and refusal are covered by tests only, not yet clicked in the app. A parent
  folder's `.mcp.json` is approved by that folder's entry in `~/.claude.json`; if Claude Code
  keys it by the session's folder instead, such a server shows as not approved (it fails closed).
- **MCP servers**: checked only against stub `claude` / `codex` scripts; the `claude mcp list`,
  `add` and `login` formats are from `--help` and Claude Code 2.1, not a real run. Codex servers
  have no status. Stopped at start shows the error from Loomfox starting the command itself, not
  the agent's own log. A server Loomfox didn't see before a session started (added in another
  terminal while Loomfox was closed) counts as seen when the tab first reads it, so no restart
  notice for it. Proper names for servers come from a short list of hosts and packages
  (`mcp::KNOWN`); any other server shows its key as written. Gemini CLI's `mcp add` format is
  from its `--help` only, and Loomfox doesn't read Gemini's servers back, so they aren't listed
  or edited.
  Import's file locations for Cursor, Claude Desktop and VS Code are their documented ones,
  checked against fixtures only. Use a connected account shows claude.ai's servers only:
  ChatGPT and Gemini connectors have no command that lists them, and claude.ai connectors not
  yet added to the account aren't listed anywhere Loomfox can read. Hover actions have no
  general Turn off: Claude Code has no command to turn one server off (only `/mcp` in a session),
  so Turn off is on plugin servers only. Plugins install in Claude Code only: Codex and Gemini
  have no plugin command, so nothing is written for them, and the Codex and Gemini chips only
  filter. The marketplace and install formats are from `claude plugin --help` and fixtures,
  not a real install. A plugin that installs by running a marketplace-declared command, or
  needs `--config` values, can't be installed from Loomfox yet: Claude Code refuses without a
  terminal and the card shows its error; install it with `claude plugin install` in a terminal.

- **Land on main when approved:** only the task page's Approve lands, and it lands only the
  commit the page read; a page left open while the bot commits more refuses until it is read
  again. Moving a task to Done
  with the status picker or `loomfox task move` still only moves it. A push rejected after the
  merge (a race with someone else's push, or no write access while reads work) leaves main
  merged locally and unpushed until the next approval or a push by hand. Wake prompts after the
  first (a reply in the task's chat) don't repeat the note; the skill's Rules say it.

- **Bots on Ollama**: never run against a live Ollama server or a real Claude Code or Codex;
  tests check the built args and environment, and a stub agent's view of them. The model is
  typed: there is no list from Ollama's `/api/tags` (the app has no HTTP client to ask it with).
  A session recorded on Ollama and resumed after the bot is set back to the cloud may be refused
  as changed (its provider flags aren't Loomfox's now), and a wake may reuse a live Ollama session of a
  Codex bot whose model was left unchanged. A subagent file naming a full Claude model id still
  asks Ollama for that id. A DM model picked before the bot moved to Ollama is dropped, not kept.

- **Delete task, after Undo:** there is no in-app way to bring a task back from the Trash once
  the toast is gone (the bundle and its `deleted/` record stay; put it back by hand). The kept
  `trash/<id>` branch stays until deleted by hand.

- **Needs you page** (`shell/pages/needs_you.rs`): Open lists what holds work under "Waiting on
  you" (approvals, access, questions; oldest first) and replies under "Replies to read"; the
  sidebar badge counts only the first group (the bell, menu bar, fox menu and Home still count
  every item). History holds decided approvals and read replies. J/K select, ↵ opens the full
  page, ⌘↵ runs the main action, E marks a reply read (`mail::mark_read` moves it to `cur/`, so it
  persists). Under 1100 px wide there is no preview pane and selecting opens the full page. Gaps:
  option cards show only each option's label (questions carry no descriptions), Access has no
  Undo line (no Settings access list exists yet) and no separate Deny (only Allow / Not now),
  and "Let <bot> choose" sends a fixed line back to the asking session.

- **Task panel edits in History**: core logs only status and assignee changes, so Reviewer,
  Goal, Labels, Waiting on and Agent edits don't show in the task's History.
- **Run traces in chat**: Claude Code runs from their transcript, Codex runs from their rollout
  (read-only; the format is from Codex's source and hasn't been checked against a real file; a
  rollout that doesn't read leaves the run with its status, Working with Stop and its reply).
  Codex has no permission-prompt hook, so its runs show no confirmation; compressed old rollouts
  (`.jsonl.zst`) aren't read. Agents write a command's output only once it finished, so a
  running command has no output to open. Test results come only from `cargo test`, Jest,
  Vitest and pytest output. Left out of the design because nothing records them: suggested
  replies other than the two below, and a reasoning token count. An agent's permission prompt has
  Answer (it opens where you answer it) rather than Approve / Deny in the channel. Direct chats
  don't show traces: their runs are one-shot lead runs without a transcript Loomfox reads.
- **Channel answers** (`organisms/ai/channel.rs`): a bot's post in a channel is one Message with
  its run folded to one line above the answer ("Ran 4 steps · 38s"; "Running 2 steps · 22s" with
  Stop while it works, unless a task card in the channel already has Stop), its rows under it
  when opened, and a checkpoint row for each commit the run made (as on the task page; the
  confirm card names the channel's project folder, and restores outside any task are
  `restored`/`unrestored` events with no task). Under a thread's answers, chips that act in one
  click, only from what the bots said: "Start OPN-1 with Theo" for a To do task with a bot that
  a finished answer names (at most two; it posts "@Theo start OPN-1" in the thread) and "Make
  this a task" for the newest finished answer (a queued task for you in the channel's project,
  noted in the thread). No row while no bot has finished an answer; nothing like "Ask Mira for
  the full ranking", which nothing in the data supports. With no bot members the header's faces
  and count are the bots an untagged post goes to (every hired bot), never 0, and the details
  panel names them. In the main column each top-level post shows, under it, each bot's first
  answer in its thread and Loomfox's ask for your OK while a bot waits on it (with Allow), then
  then "N more in thread" for the rest (follow-ups, your replies, later answers), or "Reply in thread" when
  there is nothing more, so the thread is always one click away, then the chips. Your own posts
  are the board's end-aligned bubble, in the channel and its threads, with their pictures, file
  chips and task cards under it and "Sent to Mira, Nadia, Reed and Theo · 4 answering" (bots that
  answered in its thread or are reading it) or "{lead} will hand this out".
  A bot held for your OK shows as "Let Nadia work in #contribution's folder"
  (`approval::folder_card_title`, the one-click Allow's words) and says what Allow grants today:
  only those bots, in the company's channel folders ("Other bots still ask"); Allow is
  `summon::allow`, which decides the folder's one Needs you item for only the note's bots.
  A task's card shows once, at its first mention in the column as shown (a post, then the answers
  under it); later mentions keep only the task's orange link.
  The thread panel shows the same Messages and everything after them. Nothing about routing
  changed: the answers still live in the post's thread.
- **Direct message turns** (`organisms/ai/dm.rs`): a DM is the same thread in a centred 720px
  column: your messages as bubbles ("Retried", "Answered in 9s" under the newest), each answer a
  Message (face, name, role, time) with Copy, Good, Bad and Retry (hover-revealed, always on the
  newest). Ratings and retries are `rated` / `retried` events with no task and the bot as `fox`.
- **Task chat turns** (`organisms/ai`): the task page's Chat is the AI Elements thread. Your
  messages are end-aligned muted bubbles that rise in (10px, 260ms, none under Reduce Motion),
  with one line under the newest: Sending…, "{bot} gets it when this turn ends", "{bot} got your
  message · 06:02" (its session's turn began after it), "{bot} is working · 9s", "Held: {bot}
  needs your OK first" (a waiting folder ask for the task) or "Answered in 3m 2s" (the first
  bot message after it). Each bot turn is one Message: the run's transcript split at your
  prompts (`run_trace::Trace::turns`, `turn_items`), its answers being the bot's chat messages
  in that turn's window (`model::window_of`). The newest turn shows its rows (Received, Thought
  for 6s, tool rows, plan steps folded under the TodoWrite step they ran in when there are two
  or more, the bot's own description edits with their diff, folder asks); earlier ones and a
  turn you wrote after fold to "Ran 6 steps · 3m 40s". A live turn ends with "Working 1m 48s ·
  step 3 of 4" and Stop; a failed one with Copy and Copy log; an answered one with Copy, Good,
  Bad and Retry (always shown on the newest answer, on hover elsewhere; Retry only on the bot's
  last turn). Good and Bad are kept as `rated` activity events ("good <ts> <session>" / "bad …"
  / "cleared …", `ts` the answer's, `session` the id of the session that gave it; pressing the
  lit one again clears it). Retry sends your message before it again to the same bot, keeping
  your draft and held files; the bubble it sent reads "Retried" (a `retried` event names its
  time). The thread reads the task's own activity lines (`TaskPageData::events`, all of them,
  oldest first). What your last message did reads only under its bubble; the line under the
  composer says what the next one will do.
  A commit the bot made in the task's folder that turn (a `git commit` call in its transcript,
  sha and subject from git's `[branch sha] subject` line) is a checkpoint row: "Theo committed
  Add the failing test · a3f9c21" with Restore and Copy sha. Restore asks first ("Reset OPN-1's
  folder to a3f9c21? Your current state is saved and can be brought back.") and then
  (`loomfox_core::checkpoint::restore`) stashes work not committed (named with the time),
  creates `loomfox/before-restore-<yyyymmdd-hhmmss>` at the current commit and runs `git reset
  --hard <sha>` in that worktree only; a `restored` event keeps sha, branch and stash. The row
  then reads "Restored to a3f9c21" with Undo, which resets to that branch, applies the stash and
  drops it (`unrestored`). Undo first saves what happened since the restore the same way: work
  not committed in a stash, and commits made since on `loomfox/before-undo-<stamp>`. Both refuse,
  changing nothing, while any run or session of the company works in that folder, whatever its
  task (folder projects share one folder): Restore says so at once ("Theo is working in this
  folder now. Stop the run first, then restore."). A failed test run
  opens by default to the failing case, its error and its app frames, framework frames folded.
  A waiting folder ask is the card "Let Mira work in contribution's folder?" with Not now and
  Allow (the same decision as Needs you; nothing grants it for you), placed in the live turn it
  stopped or, for a run held before it started, on its own after your message; once decided it
  is the row "Allowed to work in contribution's folder · by you · 06:04".
- **Find a company**: the design's rows show a line about each company ("Design studio");
  companies have no such field, so the rows show their counts instead.
- **Search inside a company**: it reads files on every change of the query (no index), so a
  company with many long chats searches more slowly. File results are task reports only, not
  project files (Code's Files panel and ⌘F/⇧⌘F search those). Workflows, approvals, mail and
  notes aren't searched yet, and a channel result opens the channel, not the post.
- **Devin cloud**:
  - A session is followed only while its tab is open; closing the tab archives it. Reopening
    doesn't pick it up again, and pausing the tab doesn't pause Devin.
  - Devin's commits aren't fetched into the task's branch, so they can't be reviewed in Loomfox;
    they are reviewed and merged on GitHub.
  - The transcript is the tab's text; there is no separate Devin transcript pane.
  - Bots using the Devin connector need `DEVIN_API_KEY` in their shell; the saved Keychain key
    isn't passed to them.
  - Only Devin's v3 organization API is used; a key with no organization of its own (for
    example an enterprise-wide one) needs `DEVIN_ORG_ID`.

- **Agent state**:
  - Claude Code doesn't report the moment you answer a permission prompt; the next
    `PreToolUse`/`PostToolUse` does.
  - Codex reports only turn completion. The host watches every session's screen instead (once
    its output settles, and on each status update): a choice on screen (a Codex command
    approval, a Claude Code dialog) is Needs you, and goes back to the earlier status once
    answered. Loomfox never answers it. The key you answer it with isn't taken for a draft at the
    prompt, and going back to Ready isn't a turn's end, so mail then goes in unless you have
    started typing.
  - Text you typed and haven't sent holds mail however long ago you typed it, also from while the
    agent worked. The host keeps track (`Info::draft`, `sent_ms`), and the screen settles it: an
    empty prompt means you deleted it (`wake::prompt_is_empty`, for Claude Code and Codex). When it
    can't be told, the mail waits. The session says so in a line at its bottom, and so does the
    line under a message you sent the bot.
  - Codex hand-offs wait for your approval: Codex's sandbox asks before a `loomfox` command
    writes outside the repository (a task, a report), and that shows as "Codex asks to run a
    command. Open the session to answer." Routing those writes through the host is planned.
  - Other agents show working or exited.
- **Agents other than Claude Code and Codex**: Gemini CLI, Cursor Agent and Grok get no
  connectors (no MCP flag); no other built-in's flags have been checked, so they get no model
  and their workers' instructions only with the first prompt. Skills in notes and dry runs need
  a run held to the company's folder, which only Claude Code has; Generate needs a one-shot mode
  (Claude Code, Codex).
  - A tab run by the app itself (`Terminal::spawn`: one-off commands, or when the session host
    can't start) reads no OSC 7501: alacritty's loop reads that PTY directly. Claude Code there
    keeps its title glyphs, which the title fallback reads.
  - An agent typed into a shell: its exit code is known only from OSC 133 D, which needs shell
    integration Loomfox doesn't install; without it, leaving the foreground reads as ready
    unless it reported `error`. Agents with neither OSC 7501 nor title glyphs fall back to
    output activity, so a startup banner counts as work.
  - If Claude Code ever sends `Stop` after `StopFailure`, ready replaces failed.
  - Sessions are not resumed or listed after a restart.
  - Quitting the app does not write `exit` lines; closing a tab does.
- **Foxes on projects**:
  - There is no file watcher. Reloads run on the timer, on focus, on exit and when a folder is
    made.
  - Taking a fox off a project is not in the UI. Tabs of a folder that disappears keep running
    but are hidden.
  - Git worktrees outside the fox folders (made by hand, or older ones of foxes that already
    have a folder) are not shown.
  - A fox with a `{fox}/…` branch can't get a `{fox}` branch. Git's message is shown, and no
    other name is picked automatically.
  - **Portraits**: New fox starts with a Portrait row: a large preview, fifteen sample foxes
    (bundled from `crates/loomfox-core/assets/portraits/`, the brand's own art), **Upload…** (PNG, JPEG or
    WebP, checked by content and decoded, up to 5 MB) and Shuffle. A random sample is
    preselected, preferring one no other fox in the company wears. The image is saved as
    `foxes/{fox}/portrait.{ext}` and `fox.toml` gets `[portrait] file = "portrait.{ext}"`
    (relative to the fox folder; the rest of the file is kept). Clicking a fox's avatar in the
    header opens the same picker as "Portrait for {fox}". Portraits show in sidebar rows, the
    header, tab badges (circular), the Run as submenu and the footer's "All N foxes".
    A picked sample can sit on any of hiring's tints (Paper, Apricot, … Stone): the Edit profile
    dialog and the bot page's Identity picker show the swatches under the samples while a sample
    is picked, and the tint is baked into the saved PNG as hiring does. A bot wearing a sample
    as drawn opens with that sample picked. Images are cached by path, so each read of the
    company compares every portrait file's size and change time with the last read and drops
    the ones that changed from gpui's cache (`data::changed_portraits`): a new face shows at
    once everywhere, including one saved by the CLI.
  - **Bot links**: a bot's face or name opens its page, in Companies only (`bot_link` and
    `bot_target` in `molecules/foxes.rs`): channel and thread posts (the rest of the row still
    opens the thread), chat card headers, the DM header, the task Chat tab, the task panel's
    Open profile beside the Assignee picker, Home's team rows (Message keeps its own action),
    the approval page (header, Asked by, the rail's bot) and Spend's top runs. On a bot's page,
    "Reports to X" opens X's, "Working on OPN-1" opens the task and the portrait (Change on
    hover) opens Identity's picker. In Code mode nothing links (only the top nav changes mode);
    its Bot profile pill keeps the Edit profile dialog.
  - The fox profile and token budgets per fox are not built yet.
- **Terminal**:
  - No mouse selection, so Cmd+C has nothing to copy.
  - Programs that don't track the mouse (vim and less by default) get no wheel; the wheel
    scrolls the scrollback there.
  - No IME composition.
  - No cursor blink.
  - Bold is not drawn as a bright color.
  - The programs' own OSC 4 color changes are ignored.
- **Tabs**:
  - Browser: ⌘W, ⌘T and other app keys may not fire while the web page has keyboard focus
    (click the tab bar first). No downloads, no find, no zoom. Recent URLs aren't saved.
  - Mobile: the screen is a picture, so taps and typing need the Simulator app (Open in
    Simulator). simctl has no tap command; adding one would need another tool (such as idb).
    Frames are about 4 a second, not video.
    No Home or rotate buttons: simctl has no command for either (they would need the Simulator
    app's menu through AppleScript/Accessibility, or idb). Light and Dark are there instead.
  - Markdown: no syntax colors in code blocks; images show their alt text. The Source editor is
    the plain text area (no line numbers).
  - File viewer: read-only, no syntax colors.
  - Tabs aren't restored after a restart.
- **+ menu**: Custom agents get no status hooks. The last-used agent is not saved across
  restarts. The submenu has no keyboard navigation of its own (→ opens it, ← and Esc close it,
  then use the mouse).
- **Static UI**: the footer's plan and token numbers, and the "IDE" and "All foxes" buttons,
  don't do anything yet. Files has no git letters.
- **Fonts**: IBM Plex Mono is not bundled. The app uses it when it is installed and falls back to
  the bundled JetBrains Mono.
- **Globes**:
  - Budgets, notifications and Activity cover only the active globe; usage still scans every
    globe. Needs you lists only the active globe's items; other globes show only how many
    approvals wait there (not questions, mail or budgets).
  - Show globes in Finder and the folder picker in New globe were not run in the screenshot
    build (it has no Finder or open panel).
  - The spec asked for ⇧⌘N and ⌃⌘1–9; those were taken, so globes use ⌥⌘N and ⌥⌘1–9.
- **Companies pages**:
  - Spend shows the month's model tokens beside the dollars, for each bot and in total. Tokens
    from your own sessions count only in the total; they have no row. Connectors shows no usage.
  - Connectors: Loomfox can't tell whether a server's sign-in is done (the agent holds it), so a
    row says which bots have it (given / no bot), not "connected". Usage this month covers only
    services with a source (Higgsfield so far). The buyer prices
    (`finance/pricing.toml`) and the plan (`finance/subscription/plan.toml`) have no page now;
    `loomfox_core::finance` still reads them. Globe connectors are
    added by sharing a company's (or in the globe's `connectors.toml`); the globe has no page of
    its own for them. Hire a bot still offers only the company's own connectors.
  - Storefront is only the Market waitlist (design board 25, without its Pro tier: selling has
    no paid tier). Market mode shows the same page, for the open company or else the active
    globe. Market isn't open, so there are no packages, orders, releases, payments or accounts,
    and the cards behind the waitlist card are empty. Publish and New package are disabled.
    Join sends the email only when you press it, to the waitlist service (`LOOMFOX_WAITLIST_URL`
    overrides its address; set but empty keeps the join on this Mac, `sent = false`, and nobody
    is told). A failed send shows the service's error and isn't remembered. The waitlist is
    per globe, not per company, and there is no way to leave it from the app (delete
    `waitlist.toml`).
  - Spend per project comes from each usage line's `project`; lines written before lines named
    their project count toward the company only. A task's spend in the tasks table is over every
    month, as on its page.
  - Spend (board 40) shows one month from `usage::month_report`: a month picker (the months with
    a usage file), Export CSV (asks where, then writes `month_csv`), Budgets (the company budget
    dialog), Home's pause banners (Keep paused hides a bot's banner across restarts by writing
    `kept_paused = true` to its `fox.toml`; Raise and resume and Resume remove it), the tiles, the daily chart with the even-pace line (the
    company budget, else the bots' budgets added up, over the month's days), a row per bot with
    its budget bar, runs and state (a removed bot's spend keeps a row, marked removed), and By
    project, By model and Most expensive runs. By project has a No project row for lines that
    name none (runs in a channel's own folder, your DMs, and older lines), so its rows add up to
    the month (`MonthReport::no_project`). A run with no task is named by where it ran, from
    its session file's folder (`usage::RunPlace`): "#studio reply", "DM with Sage", else "A
    Claude Code run in …". A workflow's dry run is a one-shot call with no session file, so it
    isn't in usage and isn't listed. A past
    month swaps At this pace and Today for Daily average and Busiest day, and has no State
    column (state is now, not then); its budget bars use today's budgets. Days are UTC days.
    Lines written before lines named their day are left out of the chart and counted under it.
    By model covers what usage records: Claude Code transcripts, so Codex and other agents'
    runs have no dollars there. A run is an agent session; a session that runs on another day
    shows in both days' bars.
  - Workflows: a schedule is weekly, daily, monthly (`kind = "monthly"`, `day` 1 to 31; a month
    without that day runs on its last, so the 31st runs on Feb 28) or only when you run it. A
    monthly slot missed by up to a month shows as missed by its date ("Jan 1 08:00"). There are
    no event triggers. The On switch writes `paused = true` to `workflow.toml` (left out when on), and a
    paused workflow's schedule starts no runs; Run now still works. "Next" is worked out from the
    schedule only while Loomfox is open, so a day it was closed is not caught up. A step's cost
    is its dispatch's spend this month, so a run whose steps haven't dispatched (or ran in an
    earlier month) shows "—". There is no search box, no per-run timeline of handoff notes
    (the design's labels between steps) and no "cost so far vs budget" bar: runs record only
    the step, status and dispatch. Templates fill Describe it on New workflow; nothing is saved
    until you save it. The run panel shows the latest run only. A saved workflow's page colours
    each step number on the chart by how it stands in the latest run (the one still going, else the
    newest), on the bot that took it, and a card whose step is under way says so; Past runs lists
    five, and All lists every run. In the editor a step's Then lists the steps after it and "End the run here":
    runs go in order, so picking one moves it up to come next, and ending here moves the step last.
    Reset to org chart turns Show whole company back on and fits the chart again; cards can't be
    dragged to new places, and steps have no Effort setting (nothing passes one to an agent).
    Stop on a working step stops the run (`workflow_run::stop`: stopped at that step, an
    approval it waited on declined) and ends that step's live session through the session host
    (`summon::stop`); only a working step has Stop, so a run waiting on you is stopped by
    declining its approval. In a stopped or failed run, the steps after it read "Not reached",
    not "Queued · will land in Needs you".
    The Workflows page is the run status board: a table (name and when it runs, every step as a
    bot face with its state glyph, the run's status badge, and Progress: "Step N of M", "Your
    review", "Exit 1 at 02:04", or the done run's day and length) and, on the right, the selected
    workflow's latest run (steps as a timeline, Stop on a working step, and the approval it waits
    on with Approve, Send back and Open task). A step under way that its bot's session cut off,
    failed or asked about says so, there and on the workflow's page. There are no filter chips,
    no On switch (it is on the workflow's page) and no Next column; templates and Ask the lead
    show only while there are no workflows. The step after a step under way
    reads "Queued · waits for <bot>". On New workflow a bot dragged from the chart onto a step
    (Steps card or Step list) does that step, or joins a one-of-several step's choices; dropped
    on Add a step it gets a new step. Runs when has no event or monthly trigger (no back end).
  - Channels: the header's Tasks N and Files each open their own view at the right (only the
    tasks, or only the folders); the faces and ⋯ › Show details open everything. Files lists the
    channel's folder (and its project's) rather than files posted there; posts carry no
    attachments. Tasks N counts the tasks named in the channel's posts. `/` in a channel's box
    offers your own skills, as in your notes: sending `/name …` saves it in your notes and runs
    it there (its answer is kept in your notes, never posted to the channel), and an unknown
    `/name` is refused rather than posted. "Hire someone for this…" and "+ Hire for this channel" open Hire a bot; the new bot
    is not added to the channel by itself. A bot's status in the picker is its worker state,
    not what it is doing. A task card's "started 12m ago" is when the task last moved to in
    progress (its `started` activity event), shown while it is in progress; "Working for 2m"
    under it is its live session's age. Your @-mention of a bot whose run is going goes to
    that run, and the box it came from says "Fern will answer at the end of the current step"
    (nothing says more exactly when). A bot woken in a channel works in the channel's
    project, else in the one project its goal's tasks are in, else (none, or several) in the
    channel's own folder (`Channel::folder`, `summon::project_for`): no repository, worktree or
    git, its run recorded with an empty project and kept in the channel's `sessions/`, and its
    prompt says "You're in #name's folder; no code project is linked." Bots a post couldn't
    wake (paused, over budget, no agent…) share one Loomfox note in the thread that names them
    ("Mira and Nadia are paused · over budget. Reed: …", `summon::answer_all`), not one note
    each. A channel's own folder is one Claude Code and Codex would ask to trust, and Loomfox
    never answers that prompt (the host types nothing into a session at a trust prompt, and a
    terminal's query replies don't count as an answer). So you give the OK in Loomfox: at hire
    ("Let Mira's agent (Claude Code) work in this company's channel folders", `trust_folders =
    true` in `fox.toml`, counted only while Loomfox also kept it, see below), or with Allow on the one note "Kit, Ren and Sora need your OK to work
    in #name's folder" (`Post::needs_ok`, `summon::allow`, `loomfox channel allow`), which
    wakes them for that post. Claude Code has no per-launch way, so Loomfox writes one key per
    channel folder in `~/.claude.json` (`projects["<folder>"].hasTrustDialogAccepted`,
    `folder_trust::trust_claude`: every other byte kept, written in one rename, never made if
    missing), at the OK, for each channel made later, and again before a wake if Claude Code
    dropped it; Codex gets `-c projects={…trusted}` for the folder. A run that still stops at
    the prompt leaves one note in its thread, not an "exit 1" card each. Every folder grant
    (`trust_folders` and `trust_projects` in `fox.toml`, "every bot" in `company.toml`, the
    grants file) counts only when Loomfox kept it too, in its own state folder
    (`folder-grants/<company folder key>.json`, `folder_trust::Kept`): bots can write the
    company folder, so a line a bot adds grants nothing. Only the app and the session host add
    to the record; anything may take from it. Bots are kept by their folder's identity
    (`fs::folder_key`), so a bot folder made again under an old id, or brought back from the
    Trash, starts with nothing kept. Grants from before this record read as none: those bots ask
    again with Allow. The command line never grants (`loomfox worker create --trust-folders`
    records the line, which counts only after Allow in the app). The header says "3 bots invited · 3 sessions": the
    members, and the runs that worked here. Not built (no data): reactions, attachments and
    "joined" system lines; a question card for a session that stops on a permission prompt
    (only questions asked into the channel get one).
  - Notes: a note that @-mentions a bot says "replies land in Needs you": the bot answers by
    mail to you, which Needs you and the inbox show; the bot's DM shows only the DM's own
    turns.
  - Project page: a task waiting on open dependencies says "Queued · waits on ALX-11" under its
    title (its badge says "Waiting on ALX-11"). The ID column shows a task's id (`KTS-4`) and
    the Agent column its agent, its run's, else its bot's. Needs you also lists the project's
    tasks that wait on you: one in review ("Piper wants a review of KTS-4", Review opens its
    page; approving is done there, not from the card) and one held for you ("No longer
    waiting" clears its block). The header line has no repo for a folder project.
  - A folder project's tasks live in `CompanyView::folder_rows`, not `rows`: Code mode reads
    `rows` and takes every row for a git checkout. Companies mode reads `task_rows()` (rows,
    then folder rows), so Home, the project, bot and task pages and channels' task cards show
    them. Before this, a company with only folder projects showed its tasks nowhere. A hard
    budget stop targets `task_rows()` too, so a bot over budget is paused in folder tasks as well.
  - Task page runs (the panel's Sessions and Activity's Runs card): a whole row opens that run on
    its bot's page (Runs tab, the run picked), so it stays in Companies; a live run keeps
    Stop, and a run of yours opens nothing. There is no Copy transcript path. A run's title
    is what its agent said when that is a sentence, else the task's title (a bare hook event
    name like "SessionStart" says nothing, as on the bot page). The Runs card's columns
    have fixed widths (badge at least 132px, runtime, cost, Stop or chevron); a wider badge
    takes room from the title, never from its neighbours.
  - Channels and notes: the composer's box is bare inside its card, with `@` and `/` (start a
    command) under it; a note's actions and a skill's answer are drawn as on the board (chips,
    and the answer in a card that carries Pin and Make a task). Task ids in a post are plain
    text, not mono: a post is one `StyledText`, and highlights can't change the font.
  - Direct: every note and every skill's answer in your notes has Pin and Make a task. Make a
    task makes a To do task for you (no bot) in the first listed project at once, titled by the
    note's first line with the whole note as its description, and Loomfox notes "Made ALX-14
    from this note" in the note's thread, which shows the task's card under the note. The
    workflow draft's steps can be renamed, reassigned, removed and added by hand, but not
    reordered, and a step's rule is edited only in the editor. `/` in a DM's box (the lead's
    or any bot's, and beside a channel) offers your skills as in a channel: sending `/name …`
    saves it in your notes and runs it there, never to the bot, and an unknown `/name` is
    refused.
    Each draft step's line shows who does it and its rule (a one-of-several step: how it picks,
    with each choice's face); there is no per-step connector data, so connectors show only when
    the rule names them.
  - Skills: Review changes and See the diff are not built (an update shows only the new version
    or the commits behind). skills.sh results show the name, repository and installs; `npx
    skills find` gives no description or version. Used by doesn't say how often a bot used a
    skill: nothing records skill use. Check for updates runs when you click it, not on a
    schedule. A git skill nested inside a bigger checkout counts as Local, and a skill copied
    from a folder doesn't remember where it came from. Open folder was not run in the screenshot
    build.
  - Needs you shows one Answer per question, except on a project's page: there a question on a
    task shows its quick replies, a button per choice its agent offered, and Reply…, which opens
    a box. Either answer goes into the task's chat (taking a block on you off) and is typed into
    the session, as the org chart's Answer does (`Shell::answer_session`). The choices are read
    back from the question's text, `Question? (A / B)` as the hook writes it
    (`task_page::quick_replies`); a question cut short or asking more (`+N more`) gets only
    Reply….
  - A project's bots are the bots with an unfinished task or a run there; there is no project
    membership list, so a bot with nothing open on the project isn't listed. The Bots tab's
    Agent column shows a bot's agent only when its profile names one. "+ Add" on Bots on
    `<project>` opens New task for the bot on that project.
  - Discovery (in the sidebar while the CEO's plan waits: hires, a draft problem statement, or
    no other bots yet) shows your brief and the CEO's one-line answer; earlier chat with the CEO
    isn't kept. First project names the first project, its channels and the workflow that works
    in it; the design's per-project budget isn't shown (no such data). Approve team approves
    each proposed hire, then the statement, and stops at the first that fails. The statement and
    the team are one column, the team's rows one line each, as on the board.
  - Org chart: the header has New workflow, and the side panel's ⋯ has the same actions as a
    bot's card. The strip over the chart counts each bot once, by its pause or hire first, then
    its most pressing live session (needs you, failed, interrupted, working, monitoring), then a
    task in review, else idle. Clicking a bot selects it for the side panel (with none picked,
    the one that needs you most); Open profile opens its page, and the panel's ⋯ has the same items as a
    card's ⋯. New workflow in the header opens New workflow. The panel's Answer works only
    for a session on a task: the answer goes into the task's chat and is typed into the
    session, as on the task page. Today counts tasks moved to Done today, sessions started
    today (time to their last report) and their spend; there is no daily budget, so the
    month's spend shows against the monthly one. The strip under the chart follows the newest
    workflow run still going (else the newest); a running step shows its bot's live session on
    the run's project. Its name opens the workflow's page. Nodes are compact cards (face, name,
    role, and one line: what its live session is on with the state's glyph, else a task in
    review or doing, a pause, or Idle); You sit on top. The chart has no zoom: it is drawn
    smaller (down to half size) to fit its card. There are no empty "Hire for" slots or
    task cards under nodes; live tasks are in the side panel. Monitoring detail ("Dev server
    for KTS-12") and credits are not shown: spend is dollars.
  - Home follows the design's board: the goal line with "N of M tasks done", the pause banner,
    the task box, then Tasks on the left (the status bar and a row per open task with its state
    badge and one button) and the four tiles, Needs you and Recent activity on the right. Live
    runs show in their task's row; there is no separate Working now card. Recent activity's
    Full log → opens Activity (`Page::Activity`, Home stays lit in the sidebar): every event in
    the company's `activity.jsonl`, newest first, read off the UI thread on opening and on each
    refresh, in Home's row style. A status move you made (`by` GOD, given by its caller in the
    process: the status picker, Start, the phone's `set_task_status`) names you: "You sent
    OPN-5 for review", "You started Mira on OPN-5", and with `detail` `phone` "You moved OPN-5
    to Review from your phone". A bot's own move names the bot. Bots can write that file too,
    so the same move gets a random move id (`mv`) and is kept, whole, in the app's own state
    folder (`your-moves/`, under `LOOMFOX_STATE_DIR`). `activity::recent` works out once, over
    the whole file in its order, which lines are yours (`activity::resolve`: the first line
    with a kept id and every field the same), and every view shows events as that left them
    (`Event::shown`). One that only says it is yours names no one ("OPN-5 went to review"), on the Mac and
    on the phone. A move made with the `loomfox` command line as you (no `LOOMFOX_FOX`; every
    command but `bridge` sets `activity::set_from_terminal`) can't be told from a bot's, since
    bots run the same command as the same user: `task::log_by` gives its line a fresh move id,
    the status it left (`from`) and the `terminal` detail, and keeps nothing. It reads as no
    one's until you answer on Needs you, where each move of the last day is its own item
    (`activity::pending_terminal`: a move id on one line only, neither kept nor declined, every
    field printing as itself by the shared `visible::needs_escape` rule, a real status left, an
    id as Loomfox makes them, and a task whose own record has the line's title and bot):
    "OPN-5 moved to Done from Terminal. Was this you?". Its row, ⌘↵, Home, the bell, banners
    and the fox menu only open it (`NeedAction::OpenTerminal`). Yes, it was me and Not me are
    built in `needs_you::terminal_row` alone and drawn only in the wide window's detail, beside
    the move in full (task, title and bot from the loaded task record, from → to, time), as
    plain escaped text, never Markdown; a narrow window can open it but not answer. They take
    no press until the move has stood selected and unchanged for the decision delay
    (`DecideGuard::settle`, restarted on selection and whenever a read changes the line). Only
    that click answers, never a toast, a banner or the phone:
    `activity::confirm_terminal` checks, at the click, that the line it showed is still in the
    file exactly so and still waits, then keeps it in `your-moves/` as an in-app move is kept,
    and it reads "You moved OPN-5 to Done from Terminal". Not me writes it to the
    `.not-yours.jsonl` beside it: the line stays no one's and the task's history adds "You said
    this wasn't you". Unanswered, it stops asking after a day (`ASK_FOR_SECS`).
    **Asks from the command line** go the same way: `loomfox approval approve 4`, `worker set
    mira --monthly-usd 20` and the rest of what only you decide, run outside every session,
    append one `terminal_ask` line (`activity::ask_from_terminal`: by you, the `terminal`
    detail, a fresh move id, and the act in `ask`, `activity::TerminalAct`) and change nothing.
    It never shows in the feed (`activity::recent` leaves it out). Needs you shows it as its own
    item only while its act applies now (`TerminalAct::shown`: the approval is waiting; the bot
    or project is there; every text prints as itself, line breaks and tabs aside): "Set Mira's
    monthly budget to $20.00?", with what it comes to read from the records it names (an
    approval's kind, who asked, its whole text and a digest of the very file text it was read
    from; a value from → to; the folder git trusts for the repository, its common git folder's,
    and which folder on disk that is, `git::repo_identity`, checked again right before trusting;
    what is known of an answer cut short). An approval that grants something (a hire, folder
    access, a browser step, a connector, held mail, a simulator: by its kind or by any of those
    parts in its file) is never asked this way: it is decided on its own page, where all of it
    shows, and the command line's ask for it is refused. Its Yes, do it waits the decision delay like a move's,
    restarted whenever what it shows changes, and `activity::confirm_ask` keeps the yes only
    while the line still waits and what it comes to, read again at the click, is what the card
    showed, and hands back the approval as read for that check (`activity::Confirmed`); then the
    app does it as its own buttons do, on that approval (`Shell::do_terminal_ask`: a decision
    through `decide_verified`, which refuses if what is on disk no longer matches it, a retry
    through `retry_item`, anything else through `TerminalAct::apply`). A bot can write the same line: it is just an
    ask, and nothing is done without your yes on the card that shows it in full. A yes is kept
    once, so it is never replayed. Nothing decides anything on a line's `by`. Left out: Reconnect (Loomfox can't tell that a connector's
    sign-in ran out) and the connectors count in Waiting on you. Needs you lists an approval as
    the board does: its kind's chip (Approve, Hire, Budget; a decision has none), what it is
    (a hire: its approval's words without "Hire", "A Translator bot"), who asks, by when, and
    Review to its page (the first row's stands out); browser steps and questions keep their own
    buttons. A bot paused at its budget asks through its banner, so Home's Needs you leaves its
    Raise budget out (the sidebar's count and the inbox still have it). Tasks lists working
    first, then in review, then what waits on you, then queued; a run with no word for a while
    goes after the ones still reporting. Waiting on you counts approvals, questions and budgets.
    The setup line shows only while the company has no tasks. Tasks' "All tasks →" shows only when the company has one
    project (it opens that project's page): there is no company-wide task list to send it to.
    When a hard budget stop pauses a bot, Recent activity gets "{bot} paused at its $N budget"
    (`budget_paused` in `activity.jsonl`, written once when the pause is written).
  - The sidebar's subtitle counts hired bots only (a hire waiting for approval is not one yet).
  - The sidebar's rows carry the board's icons (Needs you, Home, Bots, Org chart, Workflows,
    Skills, Connectors, Spend, Storefront); Find a company says "open" on the company you're in
    when it isn't the highlighted row. Group headings, column headers and field labels are
    sentence case, never small capitals in the mono face, and there are no section captions.
  - Code's activity list still draws its own status pills; Companies mode uses the shared
    task-state badge everywhere.
  - Screenshot runs have no session host, so they never show Interrupted or After restart, and
    Monitoring needs a transcript with a background job. They never reconcile runs (their
    sessions are fixtures).
  - A run's owner is known by pid: a pid the system has reused for another program keeps a
    dead owner's run going until a list from its own host (or app) says otherwise.
  - Code sidebar chips of tabs that aren't a listed session (plain shells, one-off commands)
    come from the tab's own status (`TerminalView::status`).
  - A bot's page has eight tabs, and every setting of a bot is on one of them (there is no bot
    entry in Settings any more): Profile (its `SOUL.md`, its instructions (`AGENTS.md`),
    Identity (portrait, name, role, reports to), Agent (agent, model, tasks at once), "What
    {name} may do" (its two `[permissions]`) and Pause or remove), Skills & memories (its skills,
    with Remove for its own, and its memories), Connectors (give, take away and access, plus a
    custom MCP server), Tasks, Runs, Costs, Budget (limits, alerts, when it runs out, and what it
    asks you before) and Browser (sites, actions, sign-ins, passwords). No skills show on
    Profile. Every old way into a bot's settings opens its page on the matching tab
    (`bot_edit::settings_tab`), but never switches mode (only the top nav does): in Code mode
    the bot budgets popover's row says "Change it on {name}'s page in Companies" under itself,
    and Settle shows a notice saying the same, both in place.
  - Edits on a bot's page wait in a draft (`bot_draft::BotDraft`, filled from its files when
    the page opens): while it differs from what is saved, a bar under the page says Unsaved
    changes with Discard and Save ⌘S. Save writes each changed field through the same `fox` /
    `worker` / `browser` setters (checking the name and amounts first), then shows Saved;
    Discard puts the saved values back. The draft stays across tabs. Return in a single-line
    field saves nothing. A generated soul is unsaved until Save. While a field is composing
    (Korean and the like) the bar keeps what it showed. Leaving the bot with unsaved changes
    (another bot or page, another mode, company or globe, the close button, Quit) asks Save,
    Discard or Cancel. One-shot actions still write at once and leave the draft's other
    changes alone (it is rebased on what they wrote): portrait, Pause/Resume, Remove (its
    confirm), Add skill, Raise, notes, adding or removing a site, a sign-in or a custom MCP server.
  - Skills & memories lists the notes of the bot's, the company's and the globe's `MEMORY.md`.
    Clicking a bot or company note opens it in place: Share with {company} saves it into the
    company's `memories/MEMORY.md`, Keep it {name}'s into the bot's, moving it when it lived in
    the other (added there first, then removed here); an empty note is removed. Only that note's
    lines change. Globe notes are read only here. There is no "saved from #channel" line or
    pending-note card: where a note came from isn't recorded.
  - Profile shows `SOUL.md` as line-numbered monospace lines, headings in the brand colour;
    clicking it opens the plain text field in the same lines (the numbers count hard lines, so a
    soft-wrapped line shifts them while editing). There is no soul History button: earlier
    versions aren't kept. Joined is its `hired` event, else the day its folder was made. "This
    month" counts its `done` events; "approved first time" is the share of those tasks that went
    to review once (a task sent back reaches review again).
  - Connectors' access is Read and write, Ask first or Read only (`[connector_access]` = `write`,
    `ask` or `read`). Like Read only, Ask first is a rule in the bot's instructions, not enforced
    by the server: it asks you with `loomfox send --to you` (Needs you) before changing anything
    through the connector; the server is told `LOOMFOX_ACCESS=write`.
  - Connectors' Last used and Recent use come from the tool calls in the bot's runs' Claude
    Code transcripts of the last two months (an MCP tool is `mcp__{connector id}__{tool}`), read
    when the tab opens. Codex and Devin runs keep no transcript Loomfox reads, so their calls
    don't show. There is no Full log page, and the board's account line under a connector's name
    (`studio@kitsune`) isn't known: its URL or command shows instead.
  - Tasks lists all the bot's tasks by default, live work first, then what waits on you, what
    broke, what is queued, in review and done; the line under each says how long it has worked,
    when it was interrupted, whose review it waits for, or when it was done and whether first
    time. Runs and Tasks are bare tables (no title bar), as on the boards. Runs' top card is the
    picked run (its facts, last words, task and workflow), not the board's workflow step strip; a chat run (no task) reads "Chat · project".
  - Skills & memories' Add skill opens the skills sheet straight on adding.
  - Runs lists sessions (newest first, the latest 50); a run's number shows only for dispatched
    runs. A row click picks the run for the card above the table (the newest when none is
    picked): its outcome badge, task, run number, start, agent, took, cost, tokens, the
    agent's last status line and, for a workflow step, what it handed on, with Open workflow and
    Open task (Open project for a session on no task; rows are `worker-run-row-N`). The Workflow column ("Ship weekly video #4") shows when a listed run was a
    workflow step (its dispatch is in a run's steps). A workflow's step strip isn't shown.
  - Costs "by tool" is by agent (and its models): connector costs (images, videos) aren't
    recorded. A session that started last month counts its spend on the 1st. Export CSV writes
    the tool and task lines to a file you pick. The month picker lists the months with usage; a
    past month shows every day and its average, with no "today". By task rows carry the task's
    state shape when the task still exists.
  - Budget's "When it runs out" is Pause {name} and tell me, Ask me first or Keep going
    (`[budget] hard_stop` = `true`, `"ask"` or `false`; an older Loomfox reads `"ask"` as a
    pause). Ask me first stops the bot at its limit as Pause does (its sessions pause, its next
    run waits, the pause banner shows), and Needs you asks "Allow {name} more spend?": Allow once
    lets it spend a raise's worth more this month (`extra_month` / `extra_usd`, the limit
    unchanged), the row opens Budget to raise the limit, and the banner's Keep paused keeps it
    paused. Every Raise a stopped bot is offered (the pause banner's "Raise to X and resume",
    the Needs you row, the Budget tab) is half again the limit or this month's spend, whichever
    is more (`usage::raise_past`), so it always lifts the stop. There are no per-tool caps.
    Past months show the spend only, not that month's limit.
- **Task page**: the design's plan steps, file attachments and per-step sub-agent progress have
  no data; Plan reads only a checklist written in the description, and Files lists the branch's
  changes, not uploads. A run card's cost is the usage the agent recorded; runs without usage
  show none. Activity and Related keep their earlier data (runs, history, mentions, overlaps).
- **Task page, live run**: its steps are the turn's trace rows (see Task chat turns). Agents
  without a transcript Loomfox reads (Devin) show their answers and the working row only.
  There is no Open terminal button: Code is reached from the top bar.
- **Task page, Activity › History**: All and Changes also list the files the task changed:
  each file of the branch's diff ("Sam changed shop/home.md +42 −3", timed by the last edit to
  it in a run's transcript, else the latest run's last report), then files an agent edited
  that the diff doesn't show (no repository, or the edit was undone), without counts.
- **Task Browser tab**: offscreen screenshots can't embed a web view, so the page area there is
  blank or names the last page. Always on this site can't be undone from the app yet; remove the
  line from `always` in the bot's `fox.toml`. Live cost per browser step isn't recorded, only the
  task's total.
- **Browser rules**: bots browse through the app (`loomfox browser`), checked against their
  rules. Saved passwords use the macOS Keychain only; on other systems `sign-in`
  finds none saved, so the user signs in. Page reading covers the main frame only
  (not iframes or shadow DOM). The socket and the approval files are this user's, so like
  approvals they guard against mistakes, not against a bot set on getting past them.
- **Marks and avatars**: Crush and custom agents have letter tiles; foxes without a portrait (made before portraits, or with `file = ""`) show their initial until one is chosen.

- **Phone bridge** (`crates/loomfox-bridge`, `loomfox bridge`, Settings › Computers & phones; see
  [BRIDGE.md](BRIDGE.md)): phones pair in the app and connect over Wi-Fi or Tailscale on port
  7468; there is no phone app or push alert yet. `loomfox bridge` prints what waits on you each
  time it changes (`--once` once); it never listens. The app listens for phones, on macOS, Windows
  and Linux, or the phone helper does, open or closed, once it is installed and on (`loomfox_bridge::helper`, started as
  `loomfox-app phone-helper` by a LaunchAgent, a Task Scheduler task or a systemd user unit that
  the app installs; one listener per state folder, held by `phone-listener.lock`). The phone
  helper's install was checked on macOS with stand-in commands and once with a test label (see
  BRIDGE.md); the Task Scheduler task and the systemd unit are checked only as files and command
  lines, not yet installed on a real Windows or Linux computer. A code names tailnet routes only
  while `tailscale status --json` says Running; that is checked against a stand-in `tailscale`.
  The phones keep every route (addresses and MagicDNS names), try each with a whole handshake,
  and move a link over Tailscale to the Wi-Fi when a LAN address works (BRIDGE.md, Routes);
  that is checked against the real listener on 127.0.0.1 (`loomfox-bridge/tests/phone_client.rs`),
  with `localhost` standing in for a MagicDNS name, not yet on a real tailnet. A route's
  handshake has one 5-second deadline, with a cap on bytes and Pings; a request's answer has 15 seconds per piece, with a cap on
  Pings, and a name 2 seconds to resolve to at most 4 addresses (`loomfox_link::client` and
  `route` tests, against loopback listeners).
  The helper's listener stays up only while a phone is paired, a code is shown or a phone is
  pairing (`Listener::pairing`); unproven connections never keep it, and tampered key files
  stop it at once (`loomfox-bridge/tests/helper.rs`). The helper refuses to run (exit 3) when
  `LOOMFOX_SESSION`, `LOOMFOX_HOST_DIR` or `LOOMFOX_FOX` is set, and vouches for its posts only
  after that check (`helper::run`).
  When the helper is in use (its record in the state folder says installed and on), the app
  starts no listener of its own: Show code, Cancel, Remove all phones, sign out and the connected
  list all go through the helper's control socket, and its status is asked off the UI thread at
  launch and every 3 seconds while Settings › Computers & phones or setup's phone step is open.
  With no helper, or with it turned off, the app listens as before. Install (setup's phone step,
  Settings) drops the app's listener first and lets it start again if the install fails; once per
  launch a helper of another build is restarted, and one installed from another copy of the app
  is installed again; a restart that fails leaves it off and a reinstall that fails leaves it
  removed, and either way the app listens again and says why. Turning it on waits for it to
  answer and turns it off again if it doesn't. A helper on but not answering shows Repair.
  Sign out and Remove all phones fail closed while the helper is in use
  (`loomfox_bridge::helper::forget`): the app changes the shared `authorized_phones` (and for
  Remove all phones `mac_key`) itself first, then asks the helper to cut the phone's links. A
  helper that hangs or is gone can't keep a phone: its listener reads the list at every
  handshake and every request, and every 3 seconds it cuts the links of phones no longer listed
  (`Listener::cut_unlisted`, which never writes the list). A helper that doesn't answer Remove
  all phones, or fails it, is turned off (record first, then the service, every step required);
  it counts as stopped only once `phone-listener.lock` is free (within 5 seconds), and only then
  are the files reset once more. Settings says so, and says plainly when it may still be
  running. Install, Repair, turning it on and the restart or reinstall after an update refuse a program in a place others can change (`stable_location`, `check_location`):
  the real path must not be in a temporary folder (`/tmp`, `/var/tmp`, `/private/tmp`,
  `/private/var/tmp`, `/dev/shm`, the system's temp folder, `%TEMP%`), not on a disk image or
  translocated on macOS, and on Unix every folder up to the program, and the program, must be
  yours or root's with no group or other write. A root-owned sticky folder (`/Users/Shared`) is
  allowed; on macOS a folder the `admin` group (gid 80) may write to is allowed too, since
  `/Applications` is root:admin 0775 and admins can become root anyway. A refused change touches
  nothing: the app keeps its listener and a running helper keeps running. Turning it on when
  its service names another copy of the app installs it again for this one. Tests and debug builds
  run from scratch folders under /private/tmp, so `LOOMFOX_HELPER_ANY_PLACE=1` skips the check
  there; a release build never reads it. All of this is checked with stand-in commands
  and a stand-in helper (`LOOMFOX_SCREENSHOT_HELPER`), not yet with a real launchd job from the app.
  The list covers what is read from the folder
  (approvals, messages to you, bots at their budget's stop and clashing memory, the last two to
  settle on the Mac); a session's question read from its terminal and failed Setup tabs show only
  in the app, and a session's question is answered there (it is typed into the terminal, which a
  phone never does). A folder-access request is only set aside
  (Not now) from a phone: Allow is a lasting grant, given on the Mac. A DM from a phone starts the
  bot's run and its reply lands in the conversation, but the actions a reply proposes (a task, a
  workflow) are taken only in the app.

- **Cloud computer (Pro)** (`loomfox_core::cloud_computer`, `app/src/cloud_computer.rs`,
  `shell/pages/cloud_computer.rs`): Settings › Computers & phones lists the account's Loomfox
  Cloud computer above the phones, with its page (this month's hours, use billed so far, disk,
  plan, spend cap) and the Cancel Pro sheet. A cap reached or a failed payment is one Needs you
  item and one notification for the account. The screen for each server state is an exhaustive
  match in core; hours, money and disk are the server's numbers, only formatted. A screenshot
  run shows a fixture with `LOOMFOX_SCREENSHOT_CLOUD=setup|ready|asleep|working|idle|usage|capped|payment|cancelling|kept|gone|none|unreachable`
  and `LOOMFOX_SCREENSHOT_SETUP=computers|cloud|cloud:cancel` (the row, its page, the sheet).
  The page's CPU and memory cards show a number only while the computer is awake and its machine
  reported in the last 90 seconds (it reports only while a bot works); awake with no bot at work
  reads Idle, asleep reads Asleep, and anything unknown a dash, never 0%.
  Not sent by the server yet, so not shown: when a cancel takes effect (the Cancelling screen),
  the plan's price and period end, the card's last digits, the companies stored on Cloud, and
  the disk used (the provisioned size shows instead). Move to this computer has no route yet and
  says so.
- **Loomfox Cloud sign-in** (`loomfox_core::cloud_account`, `app/src/cloud_account.rs`,
  `shell/pages/cloud_sign_in.rs`): Settings › Computers & phones offers Sign in when signed out:
  an email, then the 6-character code from the email (`POST /v1/auth/email/start`, then
  `/verify`, which also adds this Mac to the account's devices). The device token lives in the
  macOS Keychain only (service "Loomfox Cloud", account = the Cloud address), never in a file or
  a log; tests and screenshot runs keep it in memory. `LOOMFOX_CLOUD_URL` points the app at
  another Cloud (the default is `https://cloud.loomfox.ai`). Signed in, the Cloud computer is
  read at launch, every 30 seconds while Computers & phones is open and every minute otherwise,
  backing off to 5 minutes after errors; a 401 signs this Mac out. Screenshot runs:
  `LOOMFOX_SCREENSHOT_SETUP=cloud:signin|cloud:code|cloud:wrong` with no Cloud fixture.

## Publishing the crates

Publish to crates.io in dependency order, each after the one before it is live:
`loomfox-core`, `loomfox-term`, `loomfox-agents`, `loomfox-host`, `loomfox-link`, `loomfox-bridge`, then
`loomfox` (the command, which depends on all of them). The app (`loomfox-app`) isn't published.

## Later

- **Host-mediated writes for Codex**: `loomfox` in a Codex session would ask the session host
  to write tasks, mail and reports, so Codex's sandbox never has to allow writes outside the
  repository and its hand-offs run unattended without widening that sandbox.

## The `loomfox` command

`crates/loomfox-cli` builds `loomfox`, for people and agents to drive Loomfox from a shell. The
bundle ships it at `Loomfox.app/Contents/Resources/bin/loomfox`; first-run setup in the app (or
`loomfox setup cli`, which `scripts/bundle-macos.sh --install` runs) links it as
`~/.local/bin/loomfox` (`LOOMFOX_BIN_DIR`). A stale link is repaired; a file there that isn't a
link is never replaced. In this repo: `cargo run -p loomfox -- <command>`.

```sh
loomfox status                                   # folder, company, session host
loomfox open                                     # opens the app
loomfox agent-context                            # every command and option, and the bots, as JSON
loomfox bridge [--once] [--every SECS]           # what waits on you in every company, as the phone
                                                 # is shown it; refused inside a bot's session
loomfox company list | show [ID]
loomfox project list | show ID
loomfox project create --name NAME [--kind code|folder] [--init | --clone URL | --path DIR] [--trust-hooks]
loomfox project trust ID                         # let its repository's own hooks and filters run
loomfox project rename ID --name NAME            # display name; the id and folder stay
loomfox project hide ID | unhide ID              # out of the sidebar, and back
loomfox project remove ID [--trash]              # files stay; --trash only for projects Loomfox made
loomfox worker list | show ID                    # list: status, Doing / Review counts, current task
loomfox worker create --name NAME [--role R] [--reports-to ID] [--portrait sample:N|PATH]
       [--skill NAME]... [--connector NAME]... [--budget-usd N] [--why TEXT]
                                                 # from a bot: files a hire approval instead
loomfox worker rename ID --name NAME
loomfox worker set ID [--reports-to ID|you] [--monthly-usd N]   # you only
loomfox task list [--project P] [--status S] [--worker W]
loomfox task show N | start N | diff N
loomfox task create --project P --title T [--body B | --body-file F] [--worker W] [--agent A] [--start]
                                                 # without --worker the task is yours
loomfox task move N --status todo|doing|review
loomfox task assign N --worker ID | --you      # hand it to a bot, or take it back
loomfox task merge N [--commit-all]            # a merged task moved back out of Done: only Done again
loomfox task discard N [--force]
loomfox agent installed
loomfox agent launch (--task N --project P | --project P) [--agent claude] [--worker W] [--prompt TEXT]
loomfox agent list
loomfox agent read SESSION [--lines N] [--follow]
loomfox agent send SESSION TEXT [--enter]
loomfox agent keys SESSION ctrl-c|esc|enter|...
loomfox agent wait SESSION --until idle|needs-you|exit [--timeout S]
loomfox agent kill SESSION
loomfox skills install [--agent claude|codex|cursor|droid|grok|kiro|all] [--force]
loomfox skills status                            # where the skill is, and whether it is this version
loomfox setup cli [--target PATH]                # link ~/.local/bin/loomfox
loomfox setup status                             # the link, the login shell's PATH, the skills
loomfox design list | show ID                    # designs; show lists pages, versions, open comments
loomfox design create --name N --project P [--page N] [--from channel:ID|dm:BOT|task:N [--post ID]]
loomfox design rename ID --name N                # the id stays
loomfox design page add ID --name N
loomfox design draw ID [--page P] [--title T]    # the next letter, marked drawing
loomfox design save ID [--page P] --file F [--version V | --original] [--assets DIR] [--title T]
loomfox design mark ID [--page P] --version V --state drawing|failed [--note S]
loomfox design layers ID [--page P] --version V
loomfox design export ID [--page P] [--version V] --out F [--force]   # a version: one .html; else a .zip
loomfox design import ID [--page P] --file F     # .html or an image, as a new version marked imported
loomfox approval request --kind publish|budget|decision --title T [--summary S] [--on-approval S]
       [--risks S] [--file PATH]... [--decide-by TIME] [--channel C] [--project P] [--task N] [--from W]
loomfox approval list [--all] | show N
loomfox approval approve N [--note S] [--code C] | request-changes N --note S | decline N [--note S]
loomfox approval snooze N [--until TIME]          # deciding is refused inside an agent's session
loomfox approval answer N TEXT                    # a bot answers what the user asked before deciding
loomfox usage [--month 2026-12]                   # API-equivalent dollars per bot, from transcripts
loomfox browser rules [--worker W]                # a bot's browser rules
loomfox browser check STEP --url U [--worker W]   # go, ask or never, without asking anyone
loomfox browser open URL | read | back            # steps in the bot's browser tab (needs the app)
loomfox browser click N | fill N --text T | send N | pay N | download N
```

- **Words.** In the app and the CLI the AI staff member is a **bot**, and the coding tool it runs
  on (Claude Code, Codex and the like) is an **agent**; foxes are the art (portraits, the brand
  mark). The command names stay: `loomfox worker …` manages bots, `loomfox agent …` drives agent
  sessions. `loomfox fox …` and `--fox` still work as hidden aliases of `loomfox worker …`
  and `--worker`. For one version, `--json` output carries `fox` / `fox_name` / `foxes` keys next
  to the new `worker` / `worker_name` / `workers` ones; scripts should move to the new keys. On
  disk nothing changed: `foxes/{id}/fox.toml`, `fox = …` in task files and session records.

- **Output.** Text by default; `--json` on any command prints one JSON document. Failures exit 1
  with a sentence on stderr (and `{"error": ...}` on stdout with `--json`); `agent wait` exits 2
  when it times out.
- **Browser.** `loomfox browser` steps go to the app over `browser.sock` in the session host's
  folder (`loomfox_host::browser`: 0600, one JSON line each way). The app applies the bot's
  rules (`browser::gate`); the command only carries the step. A bot browses as itself: in an
  agent session `--worker` can't name another bot. Exit 3 is refused (by the rules, or by a
  decline in the last day), exit 4 waits for a browser approval whose number is in the message;
  the bot runs the step again once it is approved. Page text comes back marked as information,
  not instructions.
- **The bot's Browser tab.** The app listens on `browser.sock` while it is open
  (`organisms/browser_bridge.rs`) and runs one step at a time in the bot's own Browser tab,
  opened in its task's row (else its own row, else the company's first) and titled with its name.
  A step reads the page as text plus numbered links, buttons and fields (`data-loomfox-ref`), and
  clicks or fills by number. What an element is decides the action the rules check: a submit
  button is `send`, a download link `download`, a pay/buy/checkout label `pay`; `fill` refuses
  password fields. `loomfox browser sign-in` types the bot's saved sign-in for the page's site
  (`sign_in_for`: the host or its closest parent domain; `--as <username>` picks one of several) into the first shown password field
  and the username field before it, only on https (or this machine) and only while the page is
  still on that site. The app reads the password from the Keychain and puts it in the page; the
  bot's answer and the step log never hold it. "Ask me each time a password is filled" files a `password` approval for that username before each fill. A
  filled field is marked, so reading the page leaves its value out even after a "show password"
  toggle. With no sign-in saved, "Pause when a page asks for a
  password" files a `signin` approval: the user signs in in the bot's tab and answers "I signed
  in" (Take over opens the tab without declining it); with the switch off the step is refused. Pages in that tab can only go to sites the bot may read (or the site of the last
  step that opened a page or used an approval), so a link or redirect can't take it past its rules; a blocked page is
  named in the step's message. The user can still drive the tab: an address typed in its bar
  opens even where the bot's rules wouldn't let it.
- **Browser approvals in the app.** A waiting browser approval shows in Needs you (Home and
  Inbox) as a card with Deny, Take over and Allow once; its Approval page shows the step and the
  page with the same three buttons. The bot's Browser tab has a strip above the page: whose
  browser it is, or its first waiting step with the same buttons plus Always on this site (not
  for paying or signing in). Allow once approves, and Deny declines. Always on this site approves
  with a note and adds the action and host to the bot's `always` list, so the next such step
  there goes on its own. Nothing approves a step without the user's click. Take over declines with a note and sends the bot's tab to that page, so the
  user can take the step themselves: in Code the tab opens; elsewhere the mode stays and the tab
  is the one its pane shows when you next open Code. A bot with a waiting browser approval shows as "needs you",
  and one that took a step in the last two minutes as "browsing" (`HomeView::browsing`, from
  `browser::last_steps`).
- **Task page.** The layout of the AI Elements task boards: a 57px header (the id in mono, the
  title, "Browser waits on you" when it does, the assignee's face and name · agent, ‹ › to the
  tasks beside it, Notify, ⋯ and the panel button), the chat in the middle column (no wider than
  720, the shared composer under it) and the 320px panel on the right. The panel button, ⋯ ›
  Hide / Show details and `]` (while the page itself has focus) show or hide the panel; the
  choice is `task_panel` in `ui.json`, kept for every task and launch, and open by default.
  When the chat and panel's row is under 660pt the panel opens over the chat from the button
  instead. Fenced code and a command's output keep their lines whole and scroll sideways in
  their own box. ⋯ has Back, Hide / Show details, Activity, Related and Browser (each swaps the middle column, with Back to chat), then
  the task's own actions. The panel's Properties hold the description ("Edited by Mira · just
  now" after a bot's edit), Sessions (each open session on the task with its live state; a
  click opens it on the bot's page) and Sub-tasks; Plan, Files and Tasks tabs show when they
  have something. Run cards and status events are no longer in Chat: runs are in Sessions and
  Activity, events in Activity. The badge and the Waiting on you banner read one state
  (`home_work::task_state`): the banner shows only for Needs you (a question in a session that
  still runs). The banner says what the bot needs:
  the task's blocked reason when it is blocked on you, else the session's last detail. A run
  that stopped without reporting, was interrupted or failed gets its own banner instead
  (`task_page::ended_words`): what happened (a stopped turn quotes its last words) and the
  state's buttons, Reply (focuses the reply box while its program runs) and Mark done (the
  report `loomfox done` writes, `mark_run_done`; the task goes to review). The status menu
  has To do, In progress, In review and Done (Done merges nothing; cleanup keeps a Done
  worktree whose branch isn't in its base). Panel groups have no captions (their names are
  code comments); the Tasks tab heads each list (Parent, Sub-tasks, Waiting on, Blocking). The
  Sub-tasks card shows each sub-task with its state shape, its state line (struck through once
  done) and badge, and a progress bar. For a task in review a banner (TaskDetailReview): "Ready for your
  review.", its report's first paragraph (else its last run's line), the files its branch
  changed, Approve & mark done (to Done, logged "done") and Request changes (a note, Enter or
  Send back: posted in its chat from you as a reply is, the task back to In progress, logged
  "started"; a session still running gets it typed in, else its bot starts again in the task's
  worktree, made again if it was removed, as a new task's bot is started, with "{id} was sent
  back from review" and the note as its prompt), Runs,
  History (with each actor's face) and Related's lists as cards with a count, and the reply
  box addressed by name ("Reply to Sam", "Sam reads it at the next step"). The title keeps the
  serif of TaskDetail-xf2d (the three ALX-4 boards draw it in Inter). The right panel has tabs: Properties (work with Reviewer, links that
  always show Parent, Waiting on and Blocking, where, spend with "{bot}'s budget", about;
  Approver and Limit come from the bot's `[approvals] ask_before` and `[budget] per_task_usd`
  and are left out when it has none; Limit is shown, not enforced),
  Plan (the description's `- [ ]` / `- [x]` checklist, `task::checklist`), Files (what its
  branch changed) and Tasks (parent, sub-tasks, what it waits for, what it blocks).
- **Task controls.** The task's side panel edits through the core setters and reloads the page:
  Reviewer (You, a hired bot or No reviewer, `task::set_reviewer`), Goal (`task::set_goal`),
  Labels (✕ on a chip, + opens a box: Enter adds what is typed, the list suggests the project's
  other labels, `task::set_labels`), Waiting on (chips still open the task; ✕ removes, + adds a
  task found by id or title; tasks that already wait on this one and its parents are left out so
  no cycle can form, `task::set_deps`) and Agent (Its bot's agent or an installed agent; it
  applies to the next run, `task::set_agent`). Pickers are the dropdown menus with type-ahead and
  Esc; errors show inline. Project opens the project page, Branch has a copy button (no mode
  jump), and Pull request opens the task's PR from `tasks.prs`. The ⋯ menu has Archive /
  Unarchive (`task::archive` / `task::unarchive`; a live run is refused, a dirty worktree asks
  Archive anyway). An archived task leaves the lists; the project page's Tasks tab has
  **Archived N** to list them, and its page says how to bring it back.
- **Delete task.** Every task's ⋯ has a destructive Delete task…: the task page header, each
  row and card on the Tasks page (⋯ on hover, or right-click), a sub-task's row, and Delete (⌫)
  or the bulk bar's Delete for the picked rows (else the focused row). It works from any status,
  Done and archived included. The sheet (`organisms/task_delete_sheet.rs`, from
  `task_delete::preview`) says what goes: the task, its chat and its sessions' links; its
  folder, naming uncommitted files; its branch, "has commits not merged into <base>" when it
  does; its sub-tasks, with Delete them too or Keep them as top-level tasks; and the tasks that
  wait for it (they stop waiting). One destructive button, "Delete FRG-12". While a session
  runs on a task it takes, the button is Stop sessions and delete (kills them through the host,
  waits up to 6 s, then deletes with what the host still lists). While one of its approvals is
  being decided the button is off and the sheet says why. Without the host the app refuses
  ("Couldn't check for running sessions"); the CLI (`loomfox task delete <task>
  [--keep-subtasks]`, the same `task_delete::delete`) refuses unless the host is provably
  absent (no socket, or nothing listening: `NotFound`/`ConnectionRefused`); any other error
  (timeout, version, permission, no welcome) refuses.
  `task_delete::delete` moves the task file and its sidecars (`.chat.jsonl`, `.edits.jsonl`,
  `.files/`, `.report.md`) and its `work/{stem}` folder (`git worktree move`, so it stays a
  linked worktree with its index and untracked files) to the globe's Trash
  (`project::trash_dir()`, as fired bots and workflows) under `task-{id}/{n}-{project}-{stem}/`,
  and records it in `deleted/task-{id}.json`. A folder project's folder and a legacy
  `worktrees/{fox}` never move. Its branch is renamed to `trash/<id>`, merged or not: a delete
  never deletes a branch, and renames one only when it is provably the task's own: named
  `task/{stem}` (the name Loomfox makes) and none of `main`, `master`, the default branch
  (`origin/HEAD`), the one checked out in the repository, a base of this or any other task, or a
  branch another task names. Anything git can't answer (detached HEAD is told apart from an
  error, `git::head_branch`) leaves it alone, and the sheet says "Kept branch X: it isn't only
  this task's". Other tasks drop it from `deps`, `blocked`, `parent` and their `subtasks` order,
  each asked under its lock on what its file says then, so one that came to name it while the
  delete ran drops it too;
  each linked session gets a `{"event":"relinked","task":null}` line (the session itself is
  untouched; the host's wake and turn clocks don't count it as activity, recovery honours it);
  its approvals lose their task. The Undo toast shows for 10 s and restores from the snapshot
  the delete returned (`task_delete::undo`): only in the company it was deleted from, with the
  record in `deleted/` unchanged, the bundle directly in the Trash, the task number and short
  id not taken again, no folder at its place and its branch name free. After the toast the task
  stays in the Trash. `loomfox task discard` and `archive` are unchanged.
- **Workflow delete.** The workflow page's ⋯ beside Pause has Delete workflow…, a confirm dialog
  that moves it and its runs to the Trash (`workflow::delete`). While a run is under way the
  dialog says to stop it first and has no Delete.
- **Settings** (⌘, and the menus' Settings…) opens over the mode you are in, Companies, Code or
  Market; the top bar keeps that mode lit and Back to app returns to it. Only the top bar (and
  the View menu's mode items) change the mode.
- **Menu items keep the mode.** No File, Edit, Company or Help item (nor its shortcut) changes the
  mode; each does its job in the mode you are in, or is greyed out there (`menu_actions` in
  `organisms/menu_bar.rs`, test `menu_items_keep_the_mode`):
  - New Task… (⌘N): Companies' New task in the selected or first project (New project first
    when there is none), as + Task does; in Code, the selected row's project.
  - New Project… (⇧⌘N): the New project sheet in Companies and Code.
  - Clone from a Git Repo… (⇧⌘G): Companies' clone sheet; Code's Clone from GitHub.
  - Add Folder… (⇧⌘O) and Open a Folder… (⌘O): in Companies the folder is linked where you are
    (the Projects "+" menu's way); in Code it is added and selected.
  - Hire Bot…: Hire, over whatever page you're on, in every mode.
  - Search (⌘K): Companies' search inside the company; Code's + menu. Find (⌘F) and Find in Files
    (⇧⌘F): Code's files panel search; in Companies the same search, on Files for Find in Files.
  - Open Recent: Companies opens the project's page; Code selects its row.
  - Company › Needs You, Home, Org Chart and Spend: Companies only.
  - Help, Using the loomfox CLI and Release notes: a tab in Code with a row selected, else a dialog.
  The sheets (New task, New project, Clone) are drawn by Companies' page and Code's sidebar, so
  those items are greyed out in Market, under Settings, New company or New globe, and in Code
  while the sidebar is hidden (`sheets_drawn`). The menu bar fox may take you to Companies, as
  the top bar does: its New Task…, Search and More needs switch there when the mode you are in
  can't do them.
- **Nothing else changes the mode.** Only the top nav does (the top bar's Companies / Code /
  Market and its bell, the View menu's items, and the menu bar fox's Companies rows). Each of
  these does its job where you are (tests `in_app_actions_keep_the_mode` and
  `take_over_keeps_the_mode`, in `organisms/menu_bar.rs`):
  - ⌘K's search in a company has no Open in Code; ↵ and ⌘↵ open the result in Companies.
  - New company with a clone URL opens the Clone sheet over the new company's Home.
  - New globe's Open a code project adds the folder in the mode you are in: linked to the
    company in Companies (and Market), added and selected in Code.
  - Take over on a browser approval answers it in place; outside Code the bot's tab waits as
    its pane's tab for when you next open Code.
- **Settings › Company.** A nav row (when a company is open) with the company's Name: Save or
  Enter renames it (`project::rename_company`); the folder keeps its id.
- **Approval files and task.** The approval rail's Files are chips (basename, full path on hover);
  text and images open in the file viewer in a dialog, anything else is shown in Finder
  (`projects::reveal`); a file that is gone says "missing". Task opens the linked task.
- **Task Browser tab.** Shows the assigned bot's Browser tab (the same native page, over the
  task page) with Message (opens Chat with the reply addressed to the bot); the tabs lead back.
  When the bot has no tab open, it names the last page and offers Open its browser. Beside the
  page: its first waiting browser approval for this task with Allow once (I signed in),
  Always on this site and Deny, every bot's steps for the task oldest first
  (`browser::task_steps`, each with its task-state shape), what its rules let it do on the
  page's site, and the task's cost at the foot of the column.
- **Company.** `--company` takes an id or a name and is remembered; with one company it isn't
  needed.
- **Data commands** read and write the Loomfox folder (`LOOMFOX_ROOT`, else `~/loomfox`) through
  loomfox-core, as the app does. **Session commands** talk to the session host
  (`LOOMFOX_HOST_DIR`), starting it if needed: `agent launch` runs the agent in the task's folder
  as its fox, records its session file, and the app shows it as a tab in that task.
- **Reading a session.** `agent read` renders the program's screen through a terminal emulator,
  so it reads like what a person sees. `agent wait --until idle` uses the agent's hook statuses
  (Claude Code, Codex) and, for agents without hooks, three quiet seconds.
- **Safety.** Ids and paths are checked before use (no `..`, no paths into other projects).
  `send` and `keys` refuse a session that has ended or that the user closed. `task merge` stops
  on uncommitted changes unless `--commit-all`, and names the files on a conflict; `task discard`
  refuses uncommitted work without `--force`. Merging or discarding a task ends its sessions.
- **Live in the app.** The app watches the Loomfox folder (task files, `project.toml`, foxes,
  companies; not the code) and asks the host for new sessions every 1.5 s, so CLI changes show up
  without a restart.

Tests never use your home folder. `crates/loomfox-testenv` (a dev-dependency, never published)
gives every test binary a temporary HOME and clears `LOOMFOX_*`, `CLAUDE_CONFIG_DIR` and the like
before any test runs, so the state folder, session host and `~/loomfox` are temporary too.
Without it, code run inside the test process reads your Claude settings and rewrites the `claude`
and `codex` wrappers of the Loomfox you use. A new test binary needs a test calling
`loomfox_testenv::assert_isolated()`, which links it in; a test fails if one is missing. A test
binary also fails, when it ends, if the wrappers or launch records in the real state folder gained
anything from a test.

The tests (`cargo test -p loomfox`) run the binary in a temporary HOME, Loomfox folder and
session host, with stub agents.

## Build the macOS app

```sh
scripts/bundle-macos.sh            # builds target/release/Loomfox.app
scripts/bundle-macos.sh --install  # also copies it to /Applications
scripts/release-macos.sh           # the release zips, target/dist/Loomfox-<version>-macos-{arm64,x86_64}.zip
```

`release-macos.sh` builds from a clean tree in `target/dist-build`, with your home folder and the
checkout's path remapped out of the binaries and no `LoomfoxSourceDir` in `Info.plist`. It builds
for Apple Silicon and, cross-compiled, for Intel (`rustup target add x86_64-apple-darwin` once;
`LOOMFOX_RELEASE_ARCHS=arm64` builds one). It zips each app with `ditto -c -k --keepParent` and
prints the sha256s. It uploads nothing.

The release's notes follow [RELEASING.md](RELEASING.md); `scripts/release-notes.py` drafts them.

With a "Developer ID Application" identity in the keychain, each app is signed with it, with the
hardened runtime and a timestamp, then notarized through the notarytool keychain profile
`loomfox-notary` (`LOOMFOX_NOTARY_PROFILE`) and stapled, so it opens without a warning. Store the
profile once, with an App Store Connect API key:
`xcrun notarytool store-credentials loomfox-notary --key AuthKey_<id>.p8 --key-id <id> --issuer <issuer id>`.
Without an identity the apps are signed ad hoc and not notarized, and people open them the first
time through System Settings > Privacy & Security > Open Anyway.

The bundle holds the app (`Contents/MacOS/loomfox-app`), the command (`Contents/Resources/bin/loomfox`), `Info.plist` (bundle id `si.loomfox.app`) and the icon from `app/assets/icon/AppIcon.icns`. Fonts are compiled into the binary. It is signed ad hoc so it runs on this Mac; `LOOMFOX_SIGN_IDENTITY` signs it with a Developer ID instead, as `release-macos.sh` does. Set `LOOMFOX_ROOT` to open a folder other than `~/loomfox` (with Finder: `open --env LOOMFOX_ROOT=/path Loomfox.app`).

### Updating a running app

While Loomfox runs from `/Applications`, run `scripts/bundle-macos.sh --install` to update it:

- **Progress.** The script writes its progress to `~/Library/Application Support/Loomfox/update.json`
  (0600, replaced atomically), and the build log to `update.log` next to it. The app reads the
  file and shows a card at the bottom left: *Building update* with a bar, then *Packaging*, then
  *Installing*. The bar runs 0–90 % for compiling (counted against the last build's number of
  crates; the first build shows a sliding bar), 90–95 % for packaging and 95–100 % for installing.
  If the build fails, the card shows the first error line and **Show log**.
- **Ready.** Every build has an id, `version+commit[.dirty]`, compiled into the binary and written to
  `Info.plist` as `CFBundleVersion`. When the bundle on disk holds a different build than the one
  running, the card says *Update Available*, with **Release notes** (the commits between the two
  builds, or `RELEASE_NOTES.md` in the bundle) and **Update**.
- **Update** shows *Restarting*, quits, and a small helper waits for the old process to exit and
  opens the bundle again. Tabs keep
  running through it (see *Sessions survive quitting and updates*). If Loomfox can't quit (a
  dialog is open), the card says so.
- **×** hides the card for that build. While it is still building, a small *Updating 57%* chip in
  the footer opens it again.

### The fox in the menu bar

`app/src/status_item.rs` puts the fox in the macOS menu bar (an `NSStatusItem`, through the
`tray-icon` crate; macOS only for now). Its menu: **Open Loomfox**, the Needs you count (also the
title beside the icon when it isn't 0), **Settings…**, **Check for Updates…** and **Quit**. Every
item but Open and Quit shows the window and dispatches the same action as the app menu, so the
Shell's menu handlers do the work. **Quit** (⌘Q, here and in the Loomfox menu) is the only quit: it
leaves the session host running, so agents keep working and every row is there when Loomfox opens
again. There is no quit that ends the sessions. The icon is `app/assets/icon/MenuBarTemplate@2x.png`, the
brandbook's fox glyph as a black template image that macOS tints for the bar. View › Show in Menu
Bar hides it (`view.menu_bar_icon` in `ui.json`).

### Sessions survive quitting and updates

Tabs' programs run in a background process, `loomfox session-host`, which the app starts the
first time it opens a tab: one per user, listening on
`~/Library/Application Support/Loomfox/host.sock` (folder 0700, socket 0600; clients running as
another user are refused). It keeps the last 2 MB of each tab's output. When Loomfox starts, it
asks the host for its sessions and opens each again in its worktree, as its fox, replays the
saved output and tells the program to redraw. Closing a tab ends its program; quitting Loomfox
doesn't. The host ends each session (`run_end`: its exit line and its dispatch) when the program
ends, ends the runs an earlier host left going when it starts, and leaves
once nothing runs and no app has been connected for 10 minutes (`LOOMFOX_HOST_IDLE_SECS`).
`LOOMFOX_HOST_DIR` moves its folder; `LOOMFOX_NO_HOST=1` runs tabs inside the app as before.
To stop it: `kill $(cat ~/Library/Application\ Support/Loomfox/host.pid)` (its programs end; their rows
stay and resume when opened, see below).
SIGTERM, SIGINT and SIGHUP stop it within a few seconds (`server::stop`, after the `session-host`
command's `platform::catch_stop`): it hangs up on every program's process group, kills the groups
still there after 2 s, ends each run "host lost", removes `host.sock` and `host.pid` and exits 0.
The app's link then starts a fresh host as after any other loss. Quit and updates never signal it.

A tab whose program went with the host (killed, a logout, a reboot, an update's swap) keeps its
row: when Loomfox opens, or when a new host answers, it comes back idle with nothing running
(`TerminalView::waiting`, `shell/organisms/recovery.rs`). Opening it (its row, its tab, a click or
a key in it) starts it again on the host in its place (`loomfox_host::recover::respawn`): an agent
with its resume flag on its own conversation (`claude --resume <id>`, no prompt sent), a shell in
its folder. Nothing starts until then, except that a bot whose session waits and gets mail
(`loomfox send`, a reply) or a wake that would start its run in that folder (a channel mention,
a task sent back) has that session resumed in place and the message typed in
(`loomfox_host::recover::resume_for_mail`, and `resume_run` + `mail_run` from `summon::start`):
the same row, run and conversation go on, never a fresh run beside it. `resume_run` holds a lock
per session (in the host folder's `resuming/`) and looks at the host again under it, so two
callers never start it twice. A resume by itself waits at most `LOOMFOX_RESUME_WAIT_SECS` for that
lock; opening a tab doesn't wait at all (`recover::BUSY`: the tab stays waiting). A lock, host or
spawn failure (`NotResumed::Failed`) holds the mail or fails the wake, never a fresh run beside the
waiting session; only a session that can't go back to its folder or agent leaves the wake to a
fresh run. Locks untouched for a week are cleared. The folder is resolved once (symlinks
followed), and the gates and the spawn use that path. A run younger than `SPAWN_GRACE` with no end or resume recorded
may still be launching and isn't resumed. Its launch is made again from Loomfox's own records,
never from the session file (its agent can write it): the bot's agent now, the folder its launch
kept in its run (`Run::folder`; only its run's own folder, or, for a tab you opened for it in
Code mode, its project's repository or one of the repository's own worktrees directly under the
project's `worktrees/` or `work/`, never one git lists elsewhere), its task's key, the bot's settings, and the resume
flag with the conversation id kept in the run's record (`dispatch::Run::conversation`: chosen at
launch, `--session-id`, or at a fresh start in its place). Only those resume by themselves. An
agent that takes no id at launch (Codex, Devin) has the first id Loomfox's own hook reports kept
(`Run::reported_conversation`; only from a hook run for its own `LOOMFOX_SESSION` that shows the
`LOOMFOX_HOOK_TOKEN` its launch gave its agent, whose SHA-256 the run keeps), and a run from before ids were kept (`Run::ids_kept` false) has
its file's valid id, kept once resumed; both resume only when you open their tab, and mail for
them waits until then (a resumed Codex session says nothing at startup either). After `/clear`
Claude Code names another conversation, so that session doesn't resume and starts fresh. A file that names another agent, folder or conversation, or a flag
Loomfox doesn't give, marks the run never to start again (`dispatch::Run::not_resumable`, kept in
its record); a shell or a bot now on another agent leaves it to a fresh run. Opening a bot's
waiting tab makes its launch the same way, without the gates (`recover::plan`); opening your own
makes it from its start record with no bot identity or settings, so a file's arguments are never
replayed and your own sessions lose flags they were first started with. `resume_run` asks a fresh run's
gates about that exact folder and agent (`summon::may_resume`): a paused, over-budget or unhired bot
keeps its mail, and one whose folder trust was taken back is held with an access request in
Needs you, whatever folder the wake came from. Its mail is typed in only once its agent says it
is back itself (`wake::agent_back`: a hook or its transcript, not the "Recovered" Loomfox
writes; Claude Code's SessionStart, which may come before a dialog draws, counts only once nothing
else came for `wake::START_QUIET`; `LOOMFOX_RESUME_WAIT_SECS`, 20 s by default), else it waits for the end of a turn. A
wake taken as mail is from whoever wrote it (a post's author, Loomfox, you, a bot). The app
shows the resumed session in the waiting tab (`Shell::adopt_waiting`). Until then the session,
and its task in Companies, read Idle (`task_state`: a `host_lost` exit with its tab kept and its
folder there). An update's swap leaves them waiting the same way; the status bar's chip says
"Finish update: sessions resume when opened".

For testing, `LOOMFOX_BUNDLE_OUT`, `LOOMFOX_INSTALL_DIR` and `LOOMFOX_UPDATE_STATUS` move the bundle,
the install folder and the progress file; `LOOMFOX_UPDATE_POLL_SECS` sets how often the app looks
at its bundle (30 s by default).
