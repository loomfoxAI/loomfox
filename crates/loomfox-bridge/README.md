# loomfox-bridge

The bridge between [Loomfox](https://loomfox.si) on your computer and the Loomfox phone app.

Your phone is a remote control: your bots, their files, memory and connectors stay on your computer.
This crate is what the phone may see and do there: what waits on you across all your companies,
an answer to a command request (Allow once or Decline) or to a bot's message, a post in a channel
or a DM, and read-only tasks. Nothing else: no terminals, no files, no settings. It also holds
the phone link: pairing with a one-time code, a Noise (IK) handshake over a WebSocket, and a
listener bound only to your LAN and Tailscale addresses (run by the Loomfox app), which on the
tailnet lets in only your own untagged devices. Trust is kept
the way OpenSSH keeps it, on macOS, Windows and Linux alike: a private key file and an
authorized-phones file, both yours alone. The protocol, threat model and its accepted local
limit are in docs/BRIDGE.md.

Most people want the command instead: `cargo install loomfox`.

Source, docs and issues: <https://github.com/loomfoxAI/loomfox>. Licensed under MIT or Apache-2.0.
