# The Cloud computer image

A Loomfox Cloud computer is one Linux machine per account. Loomfox Cloud makes it, wakes it when
there is work, and puts it to sleep after a quiet period. This folder builds the image it boots:

- `loomfox`, the command line, which also runs the session host;
- `loomfox-machine` (`crates/loomfox-machine`), the entrypoint;
- git, a shell, Node, and the agent CLIs (Claude Code and Codex) at pinned versions
  (`CLAUDE_CODE_VERSION`, `CODEX_VERSION`). They are installed but never run while building.

```sh
docker build -f machine/Dockerfile -t loomfox-machine .
```

## What happens at boot

1. `tini` starts `loomfox-machine` as root.
2. The agent makes its folders on the persistent disk, `/data`. Everything outside `/data` is
   gone after a stop. As root it makes and changes only folders whose parent is root's alone,
   through a descriptor and never through a link; anything inside the agent user's home is made
   by the agent user.
   - `/data/loomfox/machine`: root's alone (0700). The machine's sign-in is kept here, in `token` (0600).
   - `/data/home`: the agent user's home folder (`loomfox`, uid 1000). The agents' own settings and
     sign-ins (`~/.claude`, `~/.codex`) live here.
   - `/data/home/loomfox`: the Loomfox folder (`LOOMFOX_ROOT`).
   - `/data/loomfox/state` and `/data/loomfox/host`: `LOOMFOX_STATE_DIR` and `LOOMFOX_HOST_DIR`.
3. It signs in to Cloud (`LOOMFOX_API_URL`). How it gets the sign-in, in order:
   1. If the provider wrote a one-time enrollment code to `/etc/loomfox/enroll_code`
      (`LOOMFOX_ENROLL_CODE_FILE`), the agent trades it at `POST /v1/cloud/computer/enroll`. The code
      may land a little after boot, so the agent watches for it: every 2 s for the first 5 minutes,
      then every 30 s. `/etc/loomfox` is root's alone, and the agent uses only a plain file owned by
      root that nobody else can read (no link), so the provider must write it as root. An agent
      session can't plant, read or delete it.
   2. Otherwise, if a sign-in is saved on the disk, the agent checks it once at
      `GET /v1/cloud/computer/machine`.
   3. Otherwise it uses the code in `LOOMFOX_ENROLL_CODE`, sent with the machine's id
      (`FLY_MACHINE_ID`) where the provider binds the code to it.

   A code works once: Cloud spends it on any try, so a refused code is never sent again and the
   agent waits for a new one. A used code file is deleted.
4. Only once signed in, with the code file gone, it starts `loomfox session-host` as the agent
   user. The host gets only the variables it needs, never the enrollment code or the sign-in. If
   the host ends, the agent starts it again.
5. While a session is at work, the agent sends `POST /v1/cloud/computer/heartbeat` every 30 s
   (`LOOMFOX_HEARTBEAT_SECS`) with the disk in use. "At work" comes from `loomfox --json agent list`,
   run as the agent user in a process group of its own (at most 64 KiB read, killed after 10 s): a session whose agent reports Working, or an agent with no status hooks
   that is still running. A session waiting on a person, ready, idle or ended doesn't count, and
   neither does a plain shell tab. Otherwise the agent sends nothing, so the computer can go to
   sleep. If a heartbeat gets a 401, the sign-in was revoked: the agent drops it and waits for a
   new code.
6. On SIGTERM it stops the session host, which ends its sessions tidily, then exits.

The agent never logs the code or the sign-in, and it refuses a Cloud address that isn't https
(except loopback, for tests).

## Settings

| Variable | Default | |
|---|---|---|
| `LOOMFOX_API_URL` | (required) | Cloud's address, without `/v1` |
| `LOOMFOX_ENROLL_CODE_FILE` | `/etc/loomfox/enroll_code` | where the provider writes a code |
| `LOOMFOX_ENROLL_CODE`, `FLY_MACHINE_ID` | | a code in the machine's settings, and the id it is bound to |
| `LOOMFOX_DATA_DIR` | `/data` | the persistent disk |
| `LOOMFOX_HEARTBEAT_SECS` | `30` | heartbeat period while a session runs |
| `LOOMFOX_ENROLL_WINDOW_SECS` | `300` | how long to look for a code quickly |
| `LOOMFOX_MACHINE_UID`, `LOOMFOX_MACHINE_GID`, `LOOMFOX_MACHINE_USER` | set by the image | the agent user |
| `LOOMFOX_BIN` | `loomfox` next to the agent | the program that runs the session host |

## CI

`.github/workflows/machine-image.yml` runs the agent's tests on Linux. It also builds the image and
boots it once, with no Cloud to talk to, on pull requests that touch it. Pushing to
`ghcr.io/loomfoxai/loomfox-machine` happens only from a manual run with "publish" ticked.
