# The phone bridge

The Loomfox phone app is a remote control for Loomfox on your Mac. Bots, files, memory and
connectors stay on the Mac. The phone connects straight to the Mac, over the same Wi-Fi or over
Tailscale. There is no relay and no Loomfox server in between. This page covers the protocol
(version 1) and the threat model.

Code: `crates/loomfox-bridge` (`proto`, `pairing`, `store`, `keychain`, `listen`, `Service`),
the phone-facing actions in `crates/loomfox-host/src/actions.rs` (`Caller::Phone`), and
Settings › Phones in `app/src/shell/pages/phones.rs`. Only the app listens for phones, and only
while it runs. No command starts a listener. A listener that runs without the app could come
later as a separate signed helper.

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
   message pairs nothing. The token check at the handshake only reads the code and changes
   nothing. Then, holding the code's lock, the Mac checks that it hasn't stopped, checks the
   token again (in constant time), burns it and stores the phone. That way two phones can't
   both use one code, and no phone is paired after the listener stops.

Only the app makes codes, and only the app listens. No command shows or accepts a code.

What makes a code stop working:

| Event | Result |
|---|---|
| A wrong token | Refused, and that address waits (see below). The code shown keeps working: it is 32 random bytes, so guessing gets nowhere, and cancelling it would let anyone on the Wi-Fi stop you pairing |
| A token after 10 minutes, or after the code is used, cancelled or replaced | Refused |
| Two phones racing with one code | The first to burn it is paired; the other gets no answer |
| The listener stopping (Settings closed, app quitting) | The code is cleared, and connections still in their handshake are closed |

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
  show a code. It stops when the last phone is signed out and no code is shown, and when the
  app quits. Phone pairing is offered on macOS only for now. On Windows and Linux the page
  says so and nothing listens.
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
  - each request is checked against the paired list again, after taking the action lock that
    Sign out also takes, so once Sign out returns no action from that phone can start;
  - one phone action runs at a time;
  - at most 2 connections per phone: a new one ends that phone's oldest, so a phone moving
    between Wi-Fi and Tailscale isn't locked out by the connections it left behind;
  - at most 60 requests per 10 seconds per phone over all its connections (reconnecting doesn't
    reset it). Going over ends the connection, and the address waits;
  - a connection idle for 10 minutes is closed.
- **Sign out.** Sign out removes the phone's key and shuts its open connections at once. A
  watcher re-reads the list twice a second, so a phone signed out by another Loomfox process
  is cut off too.

## What's kept on the Mac

- **The bridge's secret** is 32 random bytes in the macOS Keychain (service "Loomfox bridge").
  The app makes it the first time it pairs a phone. When the app creates the item, the item's
  access list trusts only that app, by its code signature, so another program running as you
  can't read it unless macOS asks you first. The app reads it once per run, off the UI thread
  at launch. Only "no such item" makes a new one. Any other Keychain error (refused,
  cancelled, a build signed differently) stops the phone link and makes nothing new, because
  a new secret would make every pairing look forged. That error is kept until you press Show
  code again, so a refused read isn't asked again on every redraw.
  **Open:** the app doesn't yet check who made an item it finds. A program running as you
  could create the item before the app ever does, with a secret it knows and access for any
  app. The app would then use that secret, and the program could write valid phone entries.
  The fixes are the data-protection keychain with the app's access group, or refusing an item
  whose access list isn't this app alone.
- **The Mac's static key** is derived from that secret (HMAC-SHA256), so it is never written to
  disk, and no file holds a key that could stand in for the Mac.
- **`phones.json`** (0600, in `bridge/` in Loomfox's state folder, which is 0700) holds the
  paired phones: public key, name, when paired, when last seen and over what. Each entry
  carries an HMAC-SHA256 over its key, name and pairing time, keyed from the bridge's secret.
  An entry without a valid MAC is ignored, logged, and dropped at the next write. That covers
  an entry planted by something else, an entry with a changed name or key, and an entry
  written under another secret. Writes take `phones.lock`, so no writer puts back a phone that
  another writer signed out. A list that can't be read is an error, never treated as
  "no phones".
- **The state folder** a release app uses is always its own platform folder.
  `LOOMFOX_STATE_DIR` counts only in debug builds and tests. Screenshot builds use their
  scratch folder and a made-up secret, never the Keychain.

## Threat model

| Who | What they can do | Why it's limited |
|---|---|---|
| Someone on the same network | Connect, replay a captured message 1 | Without the Mac's key (only in the QR code) they can't form a message 1 the Mac accepts. A replay gets the Mac's message 2, but without the ephemeral key no request follows, so nothing is paired or answered. Failures back the address off. |
| Someone who photographs the QR code | Pair a phone within 10 minutes, before yours | The code works once. Their phone appears in Paired phones, where you sign it out. Show codes only where nobody else can see them. |
| A stolen, paired phone | The v1 actions until signed out | No terminal, files, settings, folder grants or Always allow. Sign it out in Settings › Phones and it is cut off at once. |
| A bot's agent on this Mac | Run `loomfox`, or read and write files as you | No command listens for phones or makes a pairing code. An entry it writes into `phones.json` has no valid MAC, so it is ignored. The Mac's key isn't on disk to read. It can't read the secret from an item the app made without a macOS prompt naming the program (but see the open point under "What's kept on the Mac": an item it plants before the app makes one). What it can still do: put back an older copy of `phones.json`. That brings back a phone you signed out, if that phone's owner still has its key, and the phone then shows up again in Paired phones. It can also delete the list, which signs every phone out. |
| A compromised Mac account | Everything | Out of scope: it can approve the Keychain prompt, and it has Loomfox itself. |

Not covered in v1:

- macOS asks whether Loomfox may accept incoming connections the first time it listens. That
  prompt comes from the firewall, not from Loomfox.
- Push alerts. The hook for them is `listen` plus `Service::needs`. Alerts will carry only a
  short line ("Mira needs you").
- Rotating the Mac's key. Delete the "Loomfox bridge" Keychain item and pair every phone
  again.
- Rollback of `phones.json` (see the threat model). A counter kept in the Keychain beside the
  secret would catch it.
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
