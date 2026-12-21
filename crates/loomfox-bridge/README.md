# loomfox-bridge

The bridge between [Loomfox](https://loomfox.si) on your Mac and the Loomfox phone app.

Your phone is a remote control: your bots, their files, memory and connectors stay on the Mac.
This crate is what the phone may see and do there: what waits on you across all your companies,
an answer to a command request (Allow once or Decline) or to a bot's message, a post in a channel
or a DM, and read-only tasks. Nothing else: no terminals, no files, no settings. It also holds
the phone link: pairing with a one-time code, a Noise (IK) handshake over a WebSocket, and a
listener bound only to your LAN and Tailscale addresses (run by the Loomfox app). A signed app keeps the paired phones in a macOS Keychain item; an
unsigned build keeps them in memory only, so they are gone when it quits. The protocol, threat
model and the current local limit are in docs/BRIDGE.md.

Most people want the command instead: `cargo install loomfox`.

Source, docs and issues: <https://github.com/loomfoxAI/loomfox>. Licensed under MIT or Apache-2.0.
