# loomfox-fence (prototype)

This crate holds the profile the session host will put around each agent session it starts. It covers macOS only and is not wired into the host yet.

A fenced session works on its project as you: its folders, git, sign-ins and the network stay open. Loomfox's own folders stay with the host. A session reaches them only through the host's socket, and only the host writes records.

A fenced session can't change these:

- the agent settings;
- the files your shell, git and programs start from;
- the git config and hooks the host keeps.

## How it works

The host starts the agent under `/usr/bin/sandbox-exec` with the profile from `Plan::profile`, through `Plan::wrap`.

- Paths go in as `-D` parameters, matched as resolved.
- `Plan::check` refuses a plan whose opened folders are not plain folders of their own.
- Each session gets a fresh temp folder from `session_tmp`, open only to you.
- `is_sandboxed` tells the host whether a process on its socket runs inside a fence.

## Tests

`cargo test -p loomfox-fence` runs stand-in agents (shell scripts) in a throwaway home, with Loomfox folders and `PATH=/usr/bin:/bin`. No real agent runs.

`examples/fence_run.rs` runs any command inside the fence by hand.
