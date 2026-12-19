# Launch and memory benchmark

Compares Loomfox with Orca on the same Mac, each app in its own fresh profile, without touching a copy you already have open.

```sh
swiftc -O firstwin.swift -o firstwin   # times launch → first on-screen window
cp -R ../target/release/Loomfox.app .  # the build to measure
cp -R <a LOOMFOX_ROOT folder> fixture  # e.g. one made by scripts/fixture.sh
./bench.sh 5                            # writes results.csv; run 0 is a warm-up
./detail.sh                             # per-process memory at 10, 20 and 40 s
```

- **Memory**: sum of `footprint` physical footprint over every app process (Orca: main, helpers, renderer, crashpad, terminal host; Loomfox: app and session host), 60 s after launch, when the launch-time graphics memory has been released. Shells and agents aren't counted.
- **Launch**: time from exec to a window of at least 400×300 owned by the app.
- Orca runs with `--user-data-dir=<scratch>` and is stopped with SIGKILL, so its updater never installs anything.

`results-2026-12-04.csv` (MacBook Pro M3 Max, macOS 26.2, Loomfox 0.1.0 at 364d3db, Orca 1.4.286): median memory 101 MB vs 763 MB, median time to window 0.57 s vs 1.76 s.

## CPU

```sh
./cpu.sh 5   # writes cpu.csv; run 0 is a warm-up
```

- **CPU to start**: CPU seconds used by the same processes in their first 60 s.
- **CPU while idle**: their average use of one core from 60 s to 120 s with no input.

`cpu-2026-12-04.csv`: median CPU to start 0.62 s vs 8.36 s; idle 0.55 % vs 2.90 %. Orca's idle CPU is almost all in its main process. It found update 1.4.287 at launch; its shared download folder was unchanged during the runs, but update checks may still count toward its idle number.

## Typing echo under a flood

Eight programs each print 32 MiB of a coloured build log as fast as they can while you type into a ninth shell. One probe types a token and Enter, then times how long until the token is in the shell's parsed grid. It waits 20 ms, then types again until all eight floods finish.

```sh
cargo build --release -p loomfox-host --example echo_flood
(cd echo-flood && npm ci)   # node-pty 1.1.0 and @xterm/headless 6.1.0-beta.338, pinned
./echo.sh 10                # rounds per side; writes echo.csv, echo-runs.csv, echo-probes.csv
```

- **Loomfox** (`crates/loomfox-host/examples/echo_flood.rs`): the session host in its own process (`echo_flood host`, which runs `server::run`, as `session-host` does). The bench process connects the way the app does (`client::Host`), so output goes through the lanes and into the grid.
- **JavaScript** (`echo-flood/echo-flood.js`): every PTY is read with node-pty and parsed by its own @xterm/headless terminal, all on one Node main thread. That is the usual way Electron terminal apps parse PTY output. **It is not Orca.** Orca 1.4.308 reads its PTYs in a Rust host by default (`src/main/pty/rust-pty-host/rust-pty-binary-path.ts`, `isRustPtyHostEnabled`). It parses in a forked Node daemon (`src/main/daemon/sessions/session-output-plane.ts`) with its own patches to both packages, then draws again in the renderer. This bench uses the package versions Orca declares, unpatched.
- **Same work on both sides**: the same `/bin/sh -c` strings (`yes '…' | head -c 33554432` for each flood, `stty -echo; cat` for the typed shell), 80×24, 10,000 lines of scrollback and `TERM=xterm-256color`. Each side runs in a scratch `HOME` and `LOOMFOX_STATE_DIR` with `PATH=/usr/bin:/bin`.
- **Echo**: nearest-rank p50, p95 and max over the probes typed while all eight floods were still running. A flood ends when its exit has been parsed after its last output.
- **Peak memory**: the kernel's lifetime peak physical footprint, the "peak memory footprint" figure from `/usr/bin/time -l`. For Loomfox, the bench process and the host are added, so it overstates a little, because the two peaks may come at different times. The worst round is reported. The floods and the shell aren't counted.
- The sides take turns, one round each and swapping which goes first, so both run under the same machine load.

`echo-2026-12-20.csv` (MacBook Pro M3 Max, 16 cores (12 performance, 4 efficiency), 48 GB, macOS 26.2; Loomfox at f71dc83, Node 22.23.4; 10 rounds per side; per-round data in `echo-runs-2026-12-20.csv`, every probe in `echo-probes-2026-12-20.csv`):

| | probes | echo p50 | p95 | max | flood time | flood throughput | peak memory |
|---|---|---|---|---|---|---|---|
| Loomfox | 1,251 | 0.14 ms | 0.54 ms | 5.5 ms | 3.30 s | 78 MiB/s | 217 MB |
| node-pty + @xterm/headless, one thread | 3,835 | 1.44 ms | 2.78 ms | 16.5 ms | 8.26 s | 31 MiB/s | 320 MB |

Caveats:

- **The machine was busy.** Other builds kept the 1-minute load average between 15 and 21 throughout, and both sides ran under the same load. An earlier run under similar load, with the sides back to back rather than in turns, gave Loomfox a p95 of 15 ms and a max of 136 ms. Its tail grew in the rounds where the floods ran long. These numbers need a rerun on a quiet machine before they are quoted.
- **The JS floods take 2.5 times as long.** The one parser thread falls behind, the PTYs fill, and the programs wait to write. Part of why its echo stays low is that it slows the agents themselves down. Read echo together with flood time.
- **The JS side has no flow control of its own.** What it holds is what the kernel lets through, so its peak memory would differ with a different read pattern.
- **Nothing is drawn.** Neither side renders. The JS side has no Electron IPC and no renderer, so a real Electron app adds those hops to both echo and memory.
- **The old numbers aren't reproduced here.** Neither the Dec 14 measurement (1.1 ms vs 323 ms, 219 MB vs 964 MB) nor its harness was found, and this bench does not reproduce it.
