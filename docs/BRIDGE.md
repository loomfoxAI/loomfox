# The phone bridge

The Loomfox phone app is a remote control for Loomfox on your Mac. Bots, files, memory and
connectors stay on the Mac. The phone connects straight to the Mac, over the same Wi-Fi or over
Tailscale. There is no relay and no Loomfox server in between. This page covers the protocol
(version 1) and the threat model.

Code: `crates/loomfox-bridge` (`proto`, `pairing`, `store`, `listen`, `Service`), the
phone-facing actions in `crates/loomfox-host/src/actions.rs` (`Caller::Phone`), Settings ›
Phones in `app/src/shell/pages/phones.rs`, and `loomfox bridge --listen` in
`crates/loomfox-cli/src/bridge.rs`.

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

1. In Settings › Phones you press Show code. The app starts the listener, if it isn't already
   running, and makes a 32-byte random token. The token lives only in the app's memory, lasts
   10 minutes and works once.
2. The QR code is `loomfox://pair?v=1&key=<Mac public key, hex>&token=<base64url>&at=<addr:port,…>`.
3. The phone makes its own static key pair and connects. Its first handshake message carries
   its name and the token, encrypted to the Mac key it read from the QR code.
4. The Mac pairs the phone only when the phone's first request arrives after the handshake.
   That request proves the phone holds the handshake's ephemeral key, so a replayed first
   message pairs nothing. The Mac then checks the token again (in constant time), burns it and
   stores the phone's public key.

Codes are made only by the app. `loomfox bridge --listen` serves phones that are already paired
and never shows or accepts a code. So an agent that got past the CLI's agent check
(`LOOMFOX_SESSION`) still couldn't pair a phone of its own.

What makes a code stop working:

| Event | Result |
|---|---|
| A wrong token | The code shown is cancelled, and you show a new one |
| A token after 10 minutes, or after the code is used, cancelled or replaced | Refused |
| Two phones racing with one code | The first phone's first request wins |

## Wire format

The phone opens a WebSocket on TCP port **7468**, at an address from the QR code. Only binary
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

## The listener

- **Off by default.** The app starts it at launch only when a phone is paired, or when you
  show a code. It stops when the last phone is signed out and no code is shown.
  `loomfox bridge --listen` refuses to start with no phone paired, and stops when the last one
  is signed out.
- **Where it binds.** Private LAN IPv4 addresses (10/8, 172.16/12, 192.168/16) and Tailscale
  addresses: `fd7a:115c:a1e0::/48`, and 100.64/10 only on Tailscale's own interface (`utun*`,
  `tailscale*`), since that range is also used by carriers' shared NAT. It never binds a public
  address, loopback or `0.0.0.0`. If another Loomfox is already listening, the bind fails.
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
  - each request is checked against the paired list again;
  - one phone action runs at a time;
  - at most 60 requests per 10 seconds;
  - a connection idle for 10 minutes is closed.
- **Sign out.** Sign out removes the phone's key and shuts its open connections at once. A
  watcher re-reads the list twice a second, so a phone signed out by another Loomfox process
  is cut off too.

## What's kept on the Mac

Everything lives in `bridge/` in Loomfox's state folder (`LOOMFOX_STATE_DIR`, else the app's
own folder). It is never in the Loomfox folder, which agents can write. The folder is 0700.

- `mac-key.json` (0600) holds the Mac's static key pair. It is made the first time the listener
  starts. A key file that others can read is refused.
- `phones.json` (0600) holds the paired phones: public key, name, when paired, when last seen
  and over what. Writes take `phones.lock`, so no writer puts back a phone that another writer
  signed out. A list that can't be read is an error, never treated as "no phones".

## Threat model

| Who | What they can do | Why it's limited |
|---|---|---|
| Someone on the same network | Connect, replay a captured message 1 | Without the Mac's key (only in the QR code) they can't form a message 1 the Mac accepts. A replay gets the Mac's message 2, but without the ephemeral key no request follows, so nothing is paired or answered. Failures back the address off. |
| Someone who photographs the QR code | Pair a phone within 10 minutes, before yours | The code works once. Their phone appears in Paired phones, where you sign it out. Show codes only where nobody else can see them. |
| A stolen, paired phone | The v1 actions until signed out | No terminal, files, settings, folder grants or Always allow. Sign it out in Settings › Phones and it is cut off at once. |
| A bot's agent on this Mac | Run `loomfox bridge`, or read and write files as you | `loomfox bridge` is refused in agent sessions, and even past that check no command makes a pairing code. But agents run as your user: one that can write Loomfox's state folder could add its own key to `phones.json` or read `mac-key.json`. That is the same boundary Loomfox's command records in that folder already rely on (agents aren't meant to reach it), not a new one. |
| A compromised Mac account | Everything | Out of scope: it has the key files and Loomfox itself. |

Not covered in v1:

- macOS asks whether Loomfox may accept incoming connections the first time it listens. That
  prompt comes from the firewall, not from Loomfox.
- Push alerts. The hook for them is `listen` plus `Service::needs`. Alerts will carry only a
  short line ("Mira needs you").
- Rotating the Mac's key. Delete `mac-key.json` and pair every phone again.
- Session questions read from a terminal, which are answered on the Mac.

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
