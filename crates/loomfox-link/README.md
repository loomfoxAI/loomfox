# loomfox-link

The phone side of Loomfox's phone link. The iPhone and Android apps use it to pair with
Loomfox on your computer and talk to it; the computer's side (`loomfox-bridge`) uses its wire
format, so both ends read one definition.

- `proto`: the wire format, version 1: the handshake, framing and the list of requests.
- `code`: reads the pairing code (`loomfox://pair?…`) a phone scans.
- `client`: pairs, connects and asks.

The protocol and threat model are in
[docs/BRIDGE.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/BRIDGE.md).
