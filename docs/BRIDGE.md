# The phone bridge

The Loomfox phone app is a remote control for Loomfox on your computer (macOS, Windows or
Linux; "the Mac" below). Bots, files, memory and connectors stay there. The phone connects straight to the Mac, over the same Wi-Fi or over
Tailscale. There is no relay and no Loomfox server in between. This page covers the protocol
(version 1, revision 6) and the threat model.

Code: `crates/loomfox-bridge` (`pairing`, `store`, `listen`, `Service`), `crates/loomfox-link`
(the wire format both ends share, the pairing code and the phone's client),
the phone-facing actions in `crates/loomfox-host/src/actions.rs` (`Caller::Phone`), and
Settings › Phones in `app/src/shell/pages/phones.rs`. The app listens for phones while it runs.
The phone helper (`crates/loomfox-bridge/src/helper`, see [The phone helper](#the-phone-helper))
listens instead, whether the app is open or closed, if you turned it on. It is the app's own signed program,
started by a service the app installs. `loomfox bridge` never listens.

## What a phone can do

The whole list is the `proto::Request` enum. A request that doesn't parse as one of these is
answered "That isn't something a phone can ask." Unknown fields are refused too.

| Request | What it does |
|---|---|
| `companies` | The companies on this Mac, by key (`account/company`), never by path |
| `needs` | What waits on you across all companies: command requests, folder requests, messages to you, and items that are settled on the Mac (budgets at their stop, clashing memory, other approvals) |
| `allow_command` | Allow once a command request, as listed: the phone sends back the listing's `hash`, and Loomfox's own record must still match it |
| `decline_command` | Decline a command request |
| `folder_not_now` | Set a folder request aside |
| `reply` | Reply to a bot's message to you |
| `channels`, `posts`, `post` | Read a channel and post to it. A post that @-mentions nobody goes to every hired, unpaused bot |
| `bots`, `dm`, `dm_send` | Read a DM with a bot and write in it |
| `tasks` | Read the tasks |

Since revision 2 (see [Revisions](#revisions)):

| Request | What it does |
|---|---|
| `about` | This computer's name and the revision it speaks |
| `portrait` | A bot's portrait picture, base64, at most 2 MB before encoding; `null` when it has none |
| `sign_out` | Signs out the phone that asks: its key is forgotten and its connections end. It can't name another phone |
| `task` | One task in full: who made it, the bots on it, its latest steps, its channel (or the name one would get) |
| `make_channel` | Makes a channel for a task, its members the task's bots, so a post with no @-mention goes to them |
| `archive_channel`, `keep_channel` | Archive a channel (it leaves the list and stays readable), or keep a done task's channel without being asked again |
| `archived` | The archived channels |
| `delete_channel` | Deletes an archived channel and its posts for good. A channel that isn't archived is refused |

Since revision 3:

| Request | What it does |
|---|---|
| `make_tasks` | Makes the tasks a bot's DM answer proposed (`turn` is the answer's `at`), checked again against the company as it is now, and only if `shown` (since 4) is what it proposes. Nothing starts. Made once: a second press is refused |
| `set_task_status` | Moves a task from `from` (the status the phone showed: `todo`, `doing`, `review`, `done`) to `to`, as the Mac's status picker does, logged the same way. Refused when the task's status is no longer `from`, or (revision 4) when its title, body, bot or project id is no longer what `shown` says the page drew, checked on the task's record under its lock as the move writes it. Discarding, and Done for a task that merges on approval, stay on the computer |
| `start_work` | Starts a To do task on its bot (`bot`) from its page, while its `title`, `body`, bot and (revision 4) `project_id` are still what the phone showed (checked again on the task as it starts): the Mac task page's Start, through the same checks (paused, over budget, folder trust) before it moves to Doing |
| `alerts` | This phone's Apple push token (hex), or null when you turn alerts off. The computer keeps it beside the phone's record (`seen.json`), drops it when the phone signs out, and gives it only to Loomfox Cloud, whose alert says only who needs you ("Mira needs you") |
| `start_task` | Starts one task made from a DM proposal, with the checks Start on the Mac's card makes: the task is still there and still for that bot, the bot is hired and unpaused, its title and brief are what the card showed (and, since 4, the row the phone sent as `shown`), it is in To do and wasn't started before. A changed task is refused, and the card shows its new text |

Both keep presses in the same ledger the Mac's chat card uses (in Loomfox's state folder, never
a folder a bot can write), so a press on the phone shows on the Mac and the other way round.

A phone cannot:

- type into a terminal or send raw INPUT/INJECT frames;
- read files;
- change settings;
- grant folder access (every grant lasts, so it is given on the Mac);
- Always allow a command;
- decide any other approval.

These limits are enforced twice. The request type has no variant for them, and the action
itself checks `Caller::Phone` and refuses, whatever a screen showed.

Phone text reaches a bot the same way your text from the desktop does: as mail or a post,
pasted into the bot's agent session as framed, sanitized mail, through the same checks.
Nothing is pasted while someone is typing, while the agent is busy or asking, or after it has
exited. Agents are started with `exec`, so no bare shell is ever left behind to type into.
The session host's socket (`host.sock`) is never reachable from the network. The listener
only calls the same functions the desktop calls.

## Pairing

1. In Settings › Phones you press Show code. The process that listens (the app, or the phone
   helper when it runs) starts the listener, if it isn't already running, and makes a 32-byte
   random token. The token lives only in that process's memory, lasts 10 minutes and works once.
   A code the helper shows lasts while the app's connection that asked for it stays open: when
   the app quits or puts the code away, the helper cancels it.
2. The QR code is `loomfox://pair?v=1&key=<Mac public key, hex>&token=<base64url>&name=<computer name>&at=<addr:port,…>[&dns=<name:port,…>]`.
   The name lets the phone say which computer it is pairing with, even before it can reach it.
   `at` lists every address bound: the LAN addresses, and the tailnet addresses only while
   `tailscale status --json` says Running and names them as this computer's. `dns` (since
   revision 6) is the MagicDNS name at the same port, under the same rule. A phone from before
   reads `at` alone.
3. The phone makes its own static key pair and connects. Its first handshake message carries
   its name and the token, encrypted to the Mac key it read from the QR code.
4. The Mac pairs the phone only when the phone's first request arrives after the handshake.
   That request proves the phone holds the handshake's ephemeral key, so a replayed first
   message pairs nothing. The token check at the handshake only reads the code and changes
   nothing. Then, holding the code's lock, the Mac checks that it hasn't stopped, checks the
   token again (in constant time), burns it and stores the phone. That way two phones can't
   both use one code, and no phone is paired after the listener stops.

Only the app makes codes: itself, or by asking the phone helper over its socket. No command
shows or accepts a code.

What makes a code stop working:

| Event | Result |
|---|---|
| A wrong token | Refused, and that address waits (see below). The code shown keeps working: it is 32 random bytes, so guessing gets nowhere, and cancelling it would let anyone on the Wi-Fi stop you pairing |
| A token after 10 minutes, or after the code is used, cancelled or replaced | Refused |
| Two phones racing with one code | The first to burn it is paired; the other gets no answer |
| The listener stopping (Settings closed, app quitting) | The code is cleared, and connections still in their handshake are closed |

## Routes

A route is where a phone connects: an address (`192.168.1.20:7468`, `[fd7a:115c:a1e0::1]:7468`)
or a MagicDNS name and port (`studio.tail1234.ts.net:7468`). Routes only decide where to
connect. Who answers is the computer's pinned key, which the handshake checks on every route
alike, so a route a phone learned can never make another computer pass as yours.
(`loomfox_link::route`, used by both phone apps.)

- **What a phone keeps.** Every route from the pairing code (`at` and `dns`), and the routes each
  `about` names (revision 6), merged in: the route that worked last first, then the newest ones
  learned, then older ones. At most 8 LAN addresses, 4 tailnet addresses and 4 names, so old LAN
  addresses never push out a tailnet route. Both apps keep it as `loomfox_link::Paired`: the
  first builds' fields (`key`, `name`, `addrs`) are unchanged, and `hosts` and `last` (the name
  that worked last) have defaults, so a pairing kept by an older build loads, and an older
  build still reads `addrs`.
- **The order it tries.** The route that worked last, then LAN addresses, tailnet addresses and
  names. A name is resolved when it is tried, and each address it resolves to is dialled in
  turn; an address already dialled in this pass is skipped (MagicDNS usually resolves to the
  tailnet address just tried). A LAN address gets 2 seconds to take the connection, others 4,
  and the handshake 5 seconds to answer. Those 5 seconds are one deadline for the WebSocket
  upgrade and the Noise reply together: each read and write waits only for the time left, so a
  listener that trickles its answer a byte at a time, or sends Pings in its place, can't hold
  the phone longer. Before the handshake is done the phone also takes at most 32 KiB and 4
  Pings or Pongs. Any of these ends the try as Lost, and the phone moves on to the next route.
  Once the handshake is done, the deadline is lifted. Each request then has 15 seconds for its
  answer to start, and 15 more after each piece of it that comes from the computer (that
  decrypts); Pings and Pongs earn no time, and at most 8 are taken while waiting for a piece,
  since they aren't inside Noise and anyone on the path can send them. Either ends the request
  as Lost. A name gets 2 seconds to resolve, and only its first 4 addresses are dialled.
- **Never a bare probe.** Each route gets a whole handshake. The listener makes an address wait
  after any connection that doesn't prove itself (see [The listener](#the-listener)), so bare
  TCP probes, or connections opened and dropped before their first request, would lock the
  phone out.
- **A failed handshake moves on.** A stale address now used by another device (a web server,
  something that closes at once, another computer's Loomfox) fails its handshake; the phone
  tries the next route. When pairing this is safe: the computer burns a code only on the first
  request after a handshake, so a failed handshake burned nothing. Once a handshake works, the
  pinned key has answered and no other route is tried.
- **What it reports when none works.** The most telling failure of all the routes: Refused (a
  route went through the WebSocket upgrade, then ended the connection unanswered), then Busy
  (ended before the upgrade, as the listener does while an address waits, or on a tailnet
  address for a device that isn't yours; see [Tailscale](#tailscale)), then Lost, then
  Unreachable. Refused outranks Busy because a refusal on one route makes the same computer turn
  the phone's address away on the next. A route that answers as some other web server (an HTTP
  answer that isn't the upgrade) counts as Unreachable: it isn't Loomfox.
- **Moving to the Wi-Fi.** A link over a tailnet address or a name stays up while the phone
  comes home. Every 45 seconds, between requests and on a thread of its own, the phone opens a
  whole link over the computer's LAN addresses and asks `about` on it, so the computer counts it
  as proven. When that works, the phone swaps it in and drops the old link (a phone may hold two
  links, so the old one keeps answering meanwhile). LAN addresses that took the connection and
  didn't work make the next try wait twice as long, up to 10 minutes, since each costs that
  address a wait on the computer it reached; ones that didn't take it (away from home) don't.
  (`loomfox_link::Roam`.)
- **What a phone shows.** Android's Settings says "Connected over Tailscale" while the open
  link goes over a tailnet address or a name, and "Connected on this network" otherwise.

## Wire format

The phone opens a WebSocket on TCP port **7468**, over one of its [routes](#routes). Only binary
messages are used.

1. **Handshake:** `Noise_IK_25519_ChaChaPoly_BLAKE2s` from the `snow` crate, with prologue
   `loomfox-bridge/1`. The phone is the initiator and knows the Mac's static key. Each side
   proves its static key, and each connection has fresh ephemeral keys. A different protocol
   version gives a different prologue, so the handshake fails instead of being misread.
   - Message 1 payload: `{"name": "...", "token": "..."}`. The token is sent only when pairing.
   - Message 2 payload: empty.
2. **Transport:** each WebSocket message is one Noise transport message, at most 65535 bytes.
   The plaintext is a marker byte followed by a piece of JSON. The marker is `1` for the last
   (or only) piece and `0` when more pieces follow.
   - Requests must be one piece of at most 16 KiB, like `{"id": 1, "request": {"op": "needs"}}`.
   - Replies may span pieces, up to 4 MiB in all:
     `{"id": 1, "ok": …}` or `{"id": 1, "error": "…"}`.

## Revisions

The handshake prologue (`loomfox-bridge/1`) names the wire format. Requests and replies grow
inside it by revision, `loomfox_link::view::REVISION`:

- Revision 1: the requests in the first table.
- Revision 2: the second table, and more fields in replies. Every new field has a default, so a
  phone built for revision 2 reads a revision 1 computer's replies, with those fields empty.
- Revision 3: `make_tasks`, `start_task`, `set_task_status`, `start_work` and `alerts`, and `TurnView::proposal`. A revision 2 computer
  sends no proposal, so the phone shows no card; it never offers Make or Start to one.
  Also `NeedView::Command::needs_review`: the Mac's own rule (`approval::command::
  needs_review`) for a command whose one line would hide something (several lines, long, spaces
  around it, control or invisible characters). A phone then offers Approve only on the
  command's page, with the command whole and every control and invisible character drawn as its
  code (`loomfox_link::visible::shown`, the rule the Mac uses). The field **fails closed**: when
  it is missing (an older computer), a phone must read it as `true`. Android: use
  `loomfox_link::visible` and the same default.

- **Words that don't print as themselves** (revision 3). A task's title and body, and a proposed
  task's title, are drawn through `loomfox_link::visible::shown`, so every control, bidi and
  invisible character shows as its code. When `hides_anything` is true for a task's title or
  body, a phone offers no Start; when `ProposedTask::hidden` is true (missing reads as true), it
  offers neither Make nor Start, and says to do it on the computer. The computer refuses both
  too (`start_work`, `make_tasks`, `start_task`). A phone still sends the raw `title` and `body`
  it was given in `start_work`, so the computer's comparison works. Android: the same.

- Revision 6: **Routes.** A pairing code may carry `dns` (MagicDNS names, `name:port`), which a
  phone tries after the addresses; one without it pairs as before. `About::routes` lists where the
  computer can be reached now (the same rule as a code shown now), so a phone paired earlier, or
  before Tailscale came up, learns new routes without pairing again. Routes come only from a
  computer whose key the phone pinned, and they decide only where to connect, never who answers.
  Both phones keep every route, try them in turn with a whole handshake each (a stale address
  that fails its handshake moves on to the next), ask `about` again every 30 seconds to learn
  new ones, and move a link over Tailscale to the Wi-Fi without dropping it. See
  [Routes](#routes).
- Revision 4: **Make and Start act only on what the phone showed.** `ProposedTask::brief`
  carries each proposed task's brief, drawn under its title through `visible::shown`.
  `make_tasks` sends `shown`, the card's tasks as the phone was given them (`title`, `brief`,
  `assignee`, `project_id`); the computer refuses unless that is exactly what the answer proposes
  now, and refuses when more than one answer in the DM has that `turn` time, since the time
  then names neither for sure. `start_task` sends `shown`, the row as drawn (title, brief, bot
  and project); the computer refuses unless the card would show the same, before any other
  check. `set_task_status` sends `shown`, the task page as drawn, and `start_work` sends the
  `project_id` it showed; the computer refuses either when the task no longer matches, checked
  inside the move or start on the record it changes. Projects are bound by id
  (`TaskView::project_id`, `ShownTask::project_id`), never by name, which can change. Each
  phone's status picker sends the status and page as they were when it opened, and closes when the page
  changes. The rule:
  every field a card draws is bound in its request. A request without them
  (a revision 3 phone) is refused. A phone offers Make and Start, and the task page's status
  picker and Start, only to a revision 4 computer: a revision 3 one would act without checking
  what was shown. `ProposedTask::waits_for` names the tasks one waits for
  (by title; by id for one made elsewhere), drawn as "Waits for: …", and is part of each
  `ShownTask`; `make_tasks` is refused when a task waited for shares its title with another.
- **Settle on proposal cards** (revision 4, both phones). As on Needs you cards, a press on
  Make, Start or Start all is ignored until 500 ms after the card appeared, moved in the
  conversation, or drew anything different: whether it is made, and each task's id, title,
  brief, bot, project, line and whether it may start. A card is keyed by its place in the
  conversation, never by its time alone, and stays pressed until the conversation has been read
  again after the press. The task page (both phones) does the same for its status picker and Start, and
  Needs you cards on both phones settle under their key plus the whole need. Each phone takes
  the fingerprint from `drawn()` on the view type (`ProposalView`, `TaskDetail`, `NeedView`),
  which serializes all of it, so a field added later is covered too.

A phone asks `about` first. A computer on revision 1 answers "That isn't something a phone can
ask.", and the phone says to update Loomfox on that computer before it uses a revision 2
request. A new revision only adds requests and defaulted fields. Anything else needs a new
prologue.

The reply types are in `crates/loomfox-link/src/view.rs`, shared by the Mac and both phone
apps. Fields added in revision 2:

| Type | Fields |
|---|---|
| `NeedView::Command` | `bot_id`, `why` (in words, never empty), `task` (the id the hook recorded; its title is empty and `steps` stay empty, since both live in files bots can write) |
| `NeedView::Folder` | `bot_ids`, `project`, `task` |
| `NeedView::Message` | `from_id`, `agent`, `choices` (the answers a channel question offers), `channel` and `thread`. For a bot calling you in a channel, `body` is the post's own words, and a `post` in that thread answers it as in the channel |
| `NeedView::OnMac` | `from_id` |
| `ChannelView` | `task`, `task_status`, `answers` and `answer_ids` (who answers a post with no @-mention: never empty while the company has a hired, unpaused bot), `called_only`, `last`, `arrivals` (times of the last 100 posts not by you), `count`, `archived`, `offer_archive` |
| `PostView` | `called` (who a post of yours went to), `choices` |
| `BotView` | `agent`, `last` (the newest DM turn), `working` (the task its live run is on), `arrivals` |
| `TurnView` | `questions` |
| `TaskView` | `bot_id`, `working`, `waiting_on_you`, `line` (its latest step) |

Fields added in revision 3:

| Type | Fields |
|---|---|
| `TurnView` | `proposal`: the tasks the answer proposed (`made` false: Make offers them) or made from it (`made` true: each with its `id`, a `line` saying where it stands, and `can_start`), or why the proposal was refused (`error`) |

Fields added in revision 4:

| Type | Fields |
|---|---|
| `ProposedTask` | `brief`, `waits_for` |
| `TaskView` | `project_id` |
| `make_tasks` (request) | `shown`: a list of `{title, brief, assignee, project_id, waits_for}` |
| `start_task` (request) | `shown`: one `{title, brief, assignee, project_id, waits_for}` |
| `set_task_status` (request) | `shown`: the page as drawn, `{title, brief (the body), assignee (the bot id), project_id}` |
| `start_work` (request) | `project_id` |

Unread counts are the phone's own: it keeps when you last read each channel and DM, and counts
`arrivals` after that.

## The listener

- **Off by default.** The app (or the phone helper) starts it only when a phone is paired, or
  when you show a code. It stops when the last phone is signed out and no code is shown, and when
  the app quits (the helper: when it is turned off or removed). Phone pairing is offered on
  macOS, Windows and Linux.
- **What keeps the helper's listener up.** A paired phone, a code shown, or a phone in the middle
  of pairing (it has used the code, and its record isn't written yet). Open connections that
  haven't proved themselves don't count: anyone on the network can open one. When the key files
  read as tampered with, the helper stops its listener at once, whatever is open or shown.
- **One listener per state folder.** It holds `phone-listener.lock` in Loomfox's state folder
  for as long as it runs, so the app and the helper never both listen: whoever starts first
  listens, and the other is told "Another Loomfox is already listening for your phones."
- **Where it binds.** Private LAN IPv4 addresses (10/8, 172.16/12, 192.168/16) and Tailscale
  addresses: `fd7a:115c:a1e0::/48`, and 100.64/10 only on Tailscale's own interface (`utun*`,
  `tailscale*`), since that range is also used by carriers' shared NAT. It never binds a public
  address, loopback or `0.0.0.0` (refused outright). Addresses come from this computer's
  interfaces, never from what Tailscale's answer says. It listens on the one bridge port
  (7468) and nothing else, and only while a phone is paired or a code is shown; the tailnet
  addresses exist only while Tailscale is up. On a tailnet address it lets in only your own
  devices (see [Tailscale](#tailscale)).
  Every 5 seconds the listener looks at the Mac's addresses again: it binds new ones (Wi-Fi
  joined after launch, a new address, Tailscale coming up) and drops ones that are gone. A
  code always names the addresses bound when it was shown.
- **Before a connection proves itself** (the HTTP upgrade and the handshake):
  - at most 32 KiB read, within 10 seconds;
  - WebSocket frames and messages capped at the Noise limit;
  - at most 4 such connections at once, and 16 in all;
  - any failure from an address makes that address wait 1 s, doubling to 5 minutes.

  An unknown key, a missing or wrong token, a key that isn't for this Mac, and a request in
  pieces all end the connection with no answer and no app data.
- **After it has proved itself:**
  - each request is checked against the paired list again, after taking the action lock that
    Sign out also takes, so once Sign out returns no action from that phone can start;
  - one phone action runs at a time;
  - at most 2 connections per phone: a new one ends that phone's oldest, so a phone moving
    between Wi-Fi and Tailscale isn't locked out by the connections it left behind;
  - at most 60 requests per 10 seconds per phone over all its connections (reconnecting doesn't
    reset it). Going over ends the connection, and the address waits;
  - a connection idle for 10 minutes is closed.
- **Sign out.** Sign out removes the phone's key and shuts its open connections at once.
  Remove all phones does the same for every phone and deletes the key, so the Mac gets a new
  one, the way a changed host key works in SSH.

## The phone helper

So a phone reaches this computer after the app quits, the app can install a helper: its own
program, started as `loomfox-app phone-helper`, inside the signed app, so the release's signature
covers it and the firewall sees the app it already knows. It runs the same listener, so a phone
gets the same handshake, the same request list, the same limits and backoff, and every action is
`Caller::Phone`.

| System | Service | Every start (install, repair, on, restart) | Off |
|---|---|---|---|
| macOS | LaunchAgent `~/Library/LaunchAgents/si.loomfox.phone-helper.plist` (`RunAtLoad`, `KeepAlive` unless it exits cleanly, `AbandonProcessGroup`) | write the plist, `launchctl bootout gui/<uid>/<label>` (its failure passes only when `launchctl print` says the job isn't loaded, within 15 seconds), then `enable` and `bootstrap gui/<uid> <plist>`. Never `kickstart` | `launchctl disable` (lasts through sign-in) and `bootout` |
| Windows | Task Scheduler task `si.loomfox.phone-helper` at your sign-in, restarted when it fails, no time limit, no battery rules | `schtasks /End` (the task's `IgnoreNew` would keep a running one), write the XML, `/Create /TN <label> /XML <file> /F`, then `/Run` | `schtasks /Change /DISABLE` and `/End` |
| Linux | systemd user unit `~/.config/systemd/user/si-loomfox-phone-helper.service` (`Restart=always`, `KillMode=process`) | write the unit, delete its drop-ins and overrides in your config folder (`systemd/user/<unit>.d`, `systemd/user.control/<unit>.d`, `systemd/user.control/<unit>`), `systemctl --user daemon-reload`, then `enable --now` and `restart` | `disable --now`. Without lingering it runs only while you are signed in |

A debug build names its service after its state folder (`si.loomfox.phone-helper.dev-<hash>`), so
a build being worked on never replaces the installed app's.

- **You never type a command.** The app installs, repairs, turns off and removes the service.
  Install counts as done only when the helper answers on its socket as the app's own build; when
  it doesn't, the service and the record are removed and the app listens itself, as before.
- **Every start registers it again.** Install, Repair, turning it on, and the restart or
  reinstall after an update never start what the service manager already holds (a loaded
  launchd job that differs from its plist, a task edited in place, a systemd drop-in or a
  pending `daemon-reload`): each registers the definition again from the app's checked program
  first, with the commands in the table. In this order: a record that says on says off first;
  the definition is registered, stopped; only then does the record say on, naming the program;
  then the service starts it and the app waits for its answer. So a start cut short reads as not
  in use and the app listens itself, and a helper the service starts finds the record on (one
  that finds it off exits cleanly, and a clean exit isn't started again). A failed install
  removes the service and the record; a failed start or restart turns it off, record first.
  Until the next start, the service manager may still start what it holds by itself (at
  sign-in, or after the helper stops). A known limit on Linux: only the unit's own drop-ins and
  overrides in your config folder are deleted. Shared drop-ins (`~/.config/systemd/user/service.d`,
  `si-.service.d` and the like) could still change `ExecStart`, but they stay because they change
  other units; so do this unit's drop-ins in `~/.local/share/systemd/user`,
  `$XDG_RUNTIME_DIR/systemd/user` and `user.control`, and in system folders.
- **The app talks to it** over `phone-helper.sock` in the state folder, as host.sock is kept: a
  folder only you can open, and each peer's user checked. It asks how the helper stands, shows
  and cancels a code, signs a phone out and removes all phones. After Remove all phones the
  helper drops its listener, so the next code carries the new key.
- **Removing fails closed.** Sign out and Remove all phones change `authorized_phones` (and
  `mac_key`) from the app first, under `phones.lock` like any change, and only then ask the
  helper to cut the phone's links. So a helper that hangs or is gone never keeps a phone you
  removed: its listener reads the list at every handshake and every request, and every few
  seconds it cuts the links of phones that are no longer listed (it only cuts links and never
  writes the list, so a phone that paired again meanwhile keeps its new record). A helper that
  doesn't answer Remove all phones, or answers with an error, is turned off, record first and
  then its service, where every step must work (`launchctl bootout`, `schtasks /End`). It counts
  as stopped only once nothing holds `phone-listener.lock`, within 5 seconds; only then are the
  files reset once more, holding that lock, in case a pairing it had under way wrote a phone
  back. Otherwise Settings says it may still be running, and the files are reset once more all
  the same. Either way a phone still listed afterwards makes Remove all phones an error.
- **Pairing stays off until the helper is gone.** Remove all phones leaves `reset_pending` in
  place until a reset is done while nothing holds `phone-listener.lock` (or the helper did its
  own reset when asked). While it is there nothing pairs, and a helper that runs stops its
  listener. A helper that couldn't be stopped leaves it there: the next start of the app or of
  the helper, and the helper every few seconds while it has no listener, reset again and look at
  the list once the lock is free, until that works. A second Remove all phones while the lock
  is still held resets the files but leaves the mark, and says the helper may still be running.
- **A pairing from before a reset is never kept.** `reset_generation` counts the resets of any
  process. A listener notes it when it starts, before it reads its key, and a phone is written
  only while the file still says the same, read under `phones.lock` right before the write. A
  listener that another process's reset left with the old key and its code pairs nothing, and
  writes no new key either.
- **Installed only from a place that stays yours.** The service starts the app's program at
  every sign-in, so Install, Repair, turning it on and the restart or reinstall after an update refuse a
  program others could swap. On macOS and Linux its real path must not be in a temporary folder
  (`/tmp`, `/var/tmp`, `/private/tmp`, `/private/var/tmp`, `/dev/shm`, the system's temp
  folder), on a disk image or translocated (macOS), and every folder up to it, and the program
  itself, must belong to you or root, with no write for the group or others. A root-owned folder
  with the sticky bit (`/Users/Shared`) is allowed, and on macOS so is one the `admin` group may
  write to (`/Applications` is root:admin 0775, and admins can become root). On Windows its real
  path must be inside `%ProgramFiles%`, `%ProgramFiles(x86)%` or `%LOCALAPPDATA%\Programs`
  (each by its real path, compared step by step, ignoring case, after any `\\?\`); anything else
  is refused, Desktop and Downloads included, as is a path with `.` or `..`, a network path, or a
  folder whose variable isn't set. Access lists aren't read there. The Windows download is a zip,
  so the helper needs it unzipped into one of those first. A refused change leaves everything as
  it was. A record naming another program than this app's, as written (the app moved), is
  installed again at launch rather than restarted. Debug builds and tests skip the place check when
  `LOOMFOX_HELPER_ANY_PLACE=1`; a release never reads it.
- **Its record** is `phone-helper.json` in the state folder: a plain file of yours alone (0600).
  One others could have written reads as none, so the app listens itself.
- **One at a time.** `phone-helper.lock` keeps a second helper for the same state folder from
  starting; it exits cleanly and isn't started again.
- **It refuses to run** inside a bot's agent session: when `LOOMFOX_SESSION`, `LOOMFOX_HOST_DIR`
  or `LOOMFOX_FOX` is set in the environment it inherits (the service starts it with arguments
  only), or when a session host is among its parents. It does nothing unless the record says it
  is installed and on, and only then vouches for the posts it writes as you.
- **Sleep.** While a bot is working (a session the host runs whose hooks last said `working`) it
  keeps the computer from idle sleep: an IOPMAssertion (`PreventUserIdleSystemSleep`, like
  `caffeinate -i`) on macOS, `SetThreadExecutionState` on Windows, `systemd-inhibit --what=idle`
  on Linux where it is there. It lets go when no bot is working. The screen still sleeps.
- **Tailscale.** It runs the `tailscale` command you installed (`status --json`, within 5
  seconds) every half minute and changes nothing (while its listener runs, the listener asks
  instead). Loomfox never bundles Tailscale and never uses `tailscale serve`: Noise is already
  end to end. See [Tailscale](#tailscale).
- **Several computers.** Each computer has its own helper, and a phone pairs with each one. There
  is no link between computers.

## Tailscale

Tailscale's default policy lets every device on a tailnet reach every port of every other
device. A cloud server someone breaks into, on the same tailnet, could then reach your computer.
Loomfox's setup asks you to install Tailscale so your phone reaches this computer away from home,
so the bridge does two things about it. It only ever reads Tailscale (`tailscale status --json`
and nothing else): it never changes your tailnet policy, never holds an admin API key, and never
works around what your policy says.

- **Its own lock.** A connection that arrives on a tailnet address (or comes from one:
  100.64/10, `fd7a:115c:a1e0::/48`, IPv4-mapped forms included) gets as far as the WebSocket
  upgrade only when Tailscale's answer names the device it comes from as yours: the same
  nonzero `UserID` as this computer's `Self`, no `Tags` (missing, null or an empty list), not
  shared in (`AltSharerUserID` zero or missing) and not a sharee's (`ShareeNode` false or
  missing), and an address no other device claims. These are the fields of Tailscale's
  `ipnstate.PeerStatus`, the `Self` and `Peer` entries of `status --json`. Anything else, a
  tagged server, another person's device, one shared with you, is closed before the upgrade and
  costs its address a wait, as a failed handshake does. If this computer carries tags itself, no
  device is yours and no phone gets in over Tailscale; the LAN works as before.
- **Fails closed on the tailnet only.** When Tailscale is missing, stopped, signed out, doesn't
  answer within its time limit, or answers in a way Loomfox doesn't read, every tailnet
  connection is refused. LAN connections never ask Tailscale and behave as before.
- **What it costs.** The answer comes from the half-minute poll and is trusted for 40 seconds.
  A device it doesn't name (a phone that just joined the tailnet) makes one connection ask again,
  waiting at most 3 seconds, and only one ask runs at a time, at most every 5 seconds, so a storm
  of connections starts no storm of processes. The answer is untrusted: it can only narrow who
  reaches the handshake, never widen it; the pinned keys still decide who is let in.
- **Settings › Computers & phones** shows "Secure your tailnet" all the time, and once, the first
  time a phone uses Tailscale, a notice that says the same. Loomfox can't tell locally whether
  your policy is still allow-all: the only places Tailscale shows this computer's packet filter
  are debug LocalAPI calls (`debug-packet-filter-rules`, `tailscale debug netmap`) that need write
  access to tailscaled (on Linux only root, the `--operator` user or an admin), are left out of
  builds without the debug feature, and whose shape "may change without notice". So it says
  "Unless you've changed your tailnet policy, every device on your tailnet can reach this computer
  on every port", and Show policy gives a policy to copy with this computer's addresses, in
  Tailscale's three steps:
  1. Remove the default allow-all rule. Tailscale has no deny rules, so whatever isn't allowed is
     blocked.
  2. Allow one way only: your own devices to this computer on the bridge port, and nothing back
     from servers. "Your own" is this computer's Tailscale login (`Self.UserID` looked up in the
     `User` map's `LoginName`, kept only if it is plain `name@domain` of letters, digits and
     `. _ % + -`): a user in `src` covers only that person's untagged devices, so other members
     of the tailnet get no rule. Without such a login the rule falls back to `autogroup:member`
     to `autogroup:self:7468`, each member's own devices only, and the rule toward servers is
     left as a comment to scope by hand.
  3. Give public-facing and cloud machines their own tag (`tag:server`), so they can be reached
     and never start connections to personal devices.

  Its `tests` check that the owner reaches the bridge port and that `tag:server` is denied on it
  and on 22. It says to back up
  the policy, keep a way back in before removing allow-all (from `acls` or `grants`), check with
  Preview rules, and links the policy editor.
- **Your policy wins.** If your tailnet policy blocks the phone, Loomfox never works around it:
  no `tailscale serve` or Funnel, no relay, no asking you to open access again. The phone keeps
  to the routes it can reach (home Wi-Fi), and Settings names the one rule to add: your login
  to this computer's addresses on the bridge port.
- **Least exposure.** The computer never starts a connection over the tailnet; it only accepts
  them, on one port, while a phone is paired or a code is shown. Phones dial.

## What's kept on the Mac

The bridge keeps trust the way OpenSSH does, the same on every system, in `bridge/` in
Loomfox's private state folder:

| File | Like | Holds |
|---|---|---|
| `mac_key` | `~/.ssh/id_ed25519` | this computer's Noise private key (Curve25519), hex |
| `authorized_phones` | `~/.ssh/authorized_keys` | one line per paired phone: its public key, when it was paired, its name |
| `phones.lock` | | held while the two files change, so two changes never lose one another. A lock counts only while the file at this path is the one locked |
| `reset_pending` | | there while Remove all phones is under way. If that fails, or the phone helper may still be running, it stays, and while it is there pairing is off |
| `reset_generation` | | how many times Remove all phones got as far as deleting the files, by any process (none means 0). Written whole (a flushed scratch file renamed into place); a pairing is kept only while it says what it said when its listener started |
| `seen.json` | | when each phone last connected, and over what. Only shown, never trusted, so a routine connection doesn't rewrite the list |

The phone pins the Mac's public key from the QR code, the way `known_hosts` pins a server.

The two trust files are checked on every read, the way OpenSSH checks a private key, and
refused when they fail:

- the folder must be a real folder (never a link) of yours that nobody else can open: 0700, or
  on Windows an access list like the files' below. Reads and changes both check it. One opened
  up to others is refused, not mended, until you use Remove all phones;
- each file is a plain file (never a link) that you own and nobody else can read. On Unix
  that means no group or other permissions. On Windows the owner and every entry in the access
  list must be you, SYSTEM or Administrators, as OpenSSH for Windows requires. Links
  are never followed (`O_NOFOLLOW`, or `FILE_FLAG_OPEN_REPARSE_POINT` on Windows), the owner and
  permissions are read from the opened file rather than its path, and at most 256 KB is read.

New files are written to a scratch name, flushed and renamed into place, and the folder is
flushed after each change, so a sign-out or Remove all phones survives a power loss. If that
last flush fails for a sign-out or Remove all phones, Settings › Phones says so. Scratch files left by a crash are deleted at the
next launch and by Remove all phones.

Remove all phones turns pairing off first, by writing `reset_pending`. It then deletes the key and
the list, and only then makes the folder private again, so old files in a folder that was opened
up are never trusted because a reset stopped halfway. The mark goes last. If the mark can't be
written (a full disk), the files are deleted all the same, and a folder that was opened up is left
that way, so pairing stays off until you try again. A `bridge/` that is yours alone but that you
can't write to (0500) is first given back your own access, or neither step would work.

If neither the mark nor the deletes work, a `bridge/` that is yours alone is still trusted, so
pairing stays on. Examples are a folder locked in Finder, or a full disk while another Loomfox
holds the lock. Whenever Remove all phones fails and couldn't write its mark, it says that phones
paired before may still be let in. That is a caution: sometimes pairing is off all the same.
Remove the `bridge/` folder by hand to sign them out.

A key or list that fails the checks, or doesn't parse, turns pairing off. It is never read as
"no phones". Settings › Phones then offers Remove all phones. Deleting a phone's line from
`authorized_phones` signs that phone out, as with `authorized_keys`.

Tests and screenshot runs keep it all in memory and write nothing to disk. A release app uses
its own platform state folder; `LOOMFOX_STATE_DIR` counts only in debug builds and tests.

## Threat model

| Who | What they can do | Why it's limited |
|---|---|---|
| Another device on your tailnet, e.g. a hacked server | Reach this computer on every port under Tailscale's default allow-all policy, the bridge port among them | On the bridge port it is closed before the upgrade unless Tailscale names it as one of your own untagged devices, and its address waits. Other ports are your tailnet policy's job: Settings › Computers & phones gives a policy in Tailscale's three steps that lets only your devices reach this computer, on the bridge port only. Loomfox never changes the policy or works around it. |
| Someone on the same network | Connect, replay a captured message 1 | Without the Mac's key (only in the QR code) they can't form a message 1 the Mac accepts. A replay gets the Mac's message 2, but without the ephemeral key no request follows, so nothing is paired or answered. Failures back the address off. Connections left open unproven don't keep the helper's listener up. |
| A device at an address the phone tries (a stale route), or on the path | Answer slowly, or send endless Pings, to hold the phone | The phone gives each route's handshake one 5-second deadline and a byte and Ping limit, then moves on. A request gets 15 seconds per piece of its answer, and Pings never extend it. A name gets 2 seconds to resolve. |
| Someone who photographs the QR code | Pair a phone within 10 minutes, before yours | The code works once. Their phone appears in Paired phones, where you sign it out. Show codes only where nobody else can see them. |
| A stolen, paired phone | The listed requests until signed out, deleting an archived channel among them | No terminal, files, settings, folder grants or Always allow. Sign it out in Settings › Phones and it is cut off at once. |
| A program running as you, a bot's agent included | Anything you can do, including editing the key files or putting back old copies | Not stopped by the bridge, as SSH doesn't stop it; see the limit below. |

**Limit (accepted, as with SSH).** A program already running as you (a bot's agent among them)
can read `mac_key`, add its own phone to `authorized_phones`, or put back an old copy of
either. SSH has the same limit: anything running as you can read `id_ed25519` or edit
`authorized_keys`. That program can already run anything you can: drive the app, read your
files, start agents. So the bridge's defences are aimed at the network and at replays. Locally
it keeps to these rules:

- `host.sock`, which carries raw terminal input, is never reachable from the network, directly
  or through the bridge. No phone request carries bytes into a terminal.
- No command starts a listener or makes a pairing code. The app listens, or the phone helper
  it installed, which refuses to start inside a bot's agent session (any of `LOOMFOX_SESSION`,
  `LOOMFOX_HOST_DIR` or `LOOMFOX_FOX` set, or a session host among its parents), and vouches for
  nothing when it refuses.
- **The helper's socket is yours, as host.sock is.** A program running as you can ask it for a
  code, as it can already add a phone to `authorized_phones`: the same limit, no wider.
- The key files are yours alone, and pairing turns off when they aren't.
- **Remove all phones rotates the key.** It deletes `mac_key` and `authorized_phones`, and the
  next pairing makes a new key. Every phone, a planted one included, then sees a key that
  doesn't match the one it pinned and must pair again with a new code. An old
  `authorized_phones` put back beside the new key brings nobody back, because those phones
  pinned the old key. Putting back the old `mac_key` as well undoes the rotation; that is the
  accepted limit above. This is the answer to a suspected break-in, like changing a host key.

Smaller limits, also left as they are:

- **macOS extended access lists aren't checked.** A 0600 file can still be opened to someone
  else with `chmod +a`, which only you or an administrator can do. OpenSSH doesn't check them
  either.
- **Remove all phones stops a pairing in progress only in the same Loomfox.** The count of
  resets that a pairing checks before it writes is kept per process. If a second copy of the app
  removes all phones while the first is in the middle of a pairing, that phone can still be
  added. It shows in Paired phones, where you can sign it out.
- **The parent folder isn't checked.** If another user can write to Loomfox's state folder, they
  can swap in an older `bridge/` of yours, with the phones it had then.
- **A folder others could write to has a gap during Remove all phones.** The folder is made
  private just before `reset_pending` is put back. Another user who puts your old files back and
  deletes the mark at that moment is only caught by the second round of deletes. If Loomfox stops
  right there, the old files are trusted. The same goes if the mark and those deletes both fail,
  and a pairing that read the old files in the meantime can write them back until it is done.
  Remove all phones then fails, and says that old phones may still be let in. That user can also
  delete `phones.lock`, so a second Loomfox gets a lock of its own. Remove all phones checks for
  that once the folder is private, and waits for the other to finish before the second round of
  deletes. If it can't get the lock in time it fails, and pairing stays off.
- **A `bridge/` you can't even open (0400) becomes trusted before it is emptied.** Pairing is off
  there until Remove all phones gives you back access. If that then fails or stops partway, the
  phones paired before may be let in.
- **Some leftovers make Remove all phones fail every time.** Examples are a folder where one of
  the bridge's files should be, a `phones.lock` that is a link or that another user holds locked,
  or a `bridge/` whose permissions you can't change back. Pairing stays off if `reset_pending`
  could be written, or if others can open the folder; if it may stay on, the error says so. Either
  way you must remove the `bridge/` folder by hand.
- **A crash while `bridge/` is first made can leave a `.bridge.<number>.<number>.tmp` folder**
  beside it, and nothing deletes it. It holds only an empty lock file, no key.

Not covered in v1:

- macOS asks whether Loomfox may accept incoming connections the first time it listens. That
  prompt comes from the firewall, not from Loomfox. The helper is the same program, so it asks
  once for both.
- Push alerts. The hook for them is `listen` plus `Service::needs`. Alerts will carry only a
  short line ("Mira needs you").
- Rotating the Mac's key while keeping the phones. Remove all phones gives the Mac a new key, and
  every phone then pairs again.
- Session questions read from a terminal, which are answered on the Mac.

## How Remove all phones is checked

A test tries every order in which these can take their steps: two copies of Loomfox removing all
phones, a third pairing a phone, and another user changing the folder where its permissions allow
that. Every step that can fail also fails, and each copy also stops at any point. It starts from
six sets of permissions on `bridge/` (0700, 0500, 0400, 0755, 0555 and 0777), with one phone
already paired.

It checks four rules:

- old files in a folder that was opened up to others are never trusted again;
- when Remove all phones reports an error, no old phone is let in, or the error says one may be;
- when it reports success, no old phone is left;
- a new key is never saved beside an old phone list.

The one exception is the gap described above, in a folder others could write to.

Its steps include counting the reset (`reset_generation`), once the folder is private and the
lock is held again, before the second deletes. A count that fails still deletes, but the reset
reports an error and leaves `reset_pending`, so pairing stays off. A reset that keeps its mark
(the phone helper may still be running) takes the same steps but the last unmark.

The test checks a model of the steps (`crates/loomfox-bridge/src/store_model.rs`), not the code
itself. So a second test runs several hundred of the model's paths on real files and fails when
the two differ: all six permissions on macOS and Linux, only a private folder on Windows. When the
steps change in `store.rs`, change the model too.

Not checked: power loss, the network, the encryption, damaged files, signing out a single phone,
a `bridge/` that is missing or not yours, and more copies of Loomfox or phones than above.

## Compared with Orca

This design takes these ideas from Orca's mobile pairing (`src/main/runtime/rpc/mobile`,
`src/shared/remote-runtime/e2ee`):

- QR codes that run out after 10 minutes;
- a direct link with a pinned desktop key;
- one paired device per key, signed out one by one;
- reply size caps.

It differs in four ways:

- **Handshake.** Orca hand-assembles X25519 + HKDF + XSalsa20/AES-GCM. We use a standard Noise
  pattern from `snow` instead of a hand-made key schedule.
- **When a code is retired.** Orca keeps a used pairing token working until the device first
  signs in with its replacement. We burn the token at the first proven request, so a code
  never outlives its pairing.
- **Who can mint codes.** Orca's headless server can make codes that never expire. Here only
  the app makes codes, and they always expire.
- **What a phone may ask.** Orca's mobile scope still reaches terminals. A Loomfox phone never
  does.

How Orca keeps its keys (read in its source at a5a67781, December 2026; nothing run):

- **Desktop private key:** a plain 0600 JSON file, `<userData>/orca-e2ee-keypair.json`
  (`src/main/runtime/rpc/server/pairing/e2ee-keypair.ts`). There is no Keychain or
  `safeStorage` for it.
- **Paired devices:** a plain 0600 JSON file, `orca-devices.json`, with token hashes and device
  public keys. Nothing signs it. Orca re-reads it about once a second and adopts outside edits on
  purpose (`device-registry-disk-merge.ts`), so a program running as you pairs a device by
  writing a row.
- **Revocation:** the set of removed devices is kept in memory only, so an old
  `orca-devices.json` restored while Orca is stopped brings revoked devices back. There is no
  counter and no key rotation on unpair. Devices paired through Orca's cloud relay are also
  revoked at the relay; direct links trust the local file alone.
- **A second instance:** Electron's single-instance lock per profile, plus re-read, merge and
  retry on save, with a temp file and rename.

We match its file-permission model and go further in three ways. Files that others can read,
or that aren't yours, turn pairing off instead of being used. Our private key file is checked
on every read. Remove all phones rotates the key, so an old copy of the list alone can't bring
a phone back (an old copy of the key as well can, as with SSH). We don't use the macOS data-protection keychain: it would need an Apple
provisioning profile, tie pairing to Apple's signing, and leave Windows and Linux out.
