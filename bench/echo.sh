#!/usr/bin/env bash
# Typing echo under an eight-program flood: Loomfox's host and terminal pipeline vs a node-pty +
# @xterm/headless pipeline on one Node thread. The sides take turns, one round each, so both
# see the same machine; each runs in a scratch HOME with PATH=/usr/bin:/bin, so no agent CLI
# can start.
# Usage: echo.sh <rounds per side>   (default 10)
# Writes echo-probes.csv (every probe), echo-runs.csv (every round) and echo.csv (summary).
set -euo pipefail
B="$(cd "$(dirname "$0")" && pwd)"
ROUNDS=${1:-10}
LF_BIN=${LF_BIN:-"$B/../target/release/examples/echo_flood"}
NODE=${NODE:-$(command -v node)}
PROBES="$B/echo-probes.csv"
RUNS="$B/echo-runs.csv"
OUT="$B/echo.csv"
SCRATCH=$(mktemp -d /tmp/lfecho.XXXXXX)
trap 'rm -rf "$SCRATCH"' EXIT

[ -x "$LF_BIN" ] || { echo "build it first: cargo build --release -p loomfox-host --example echo_flood" >&2; exit 1; }
[ -d "$B/echo-flood/node_modules" ] || (cd "$B/echo-flood" && npm ci --no-audit --no-fund)

load() { sysctl -n vm.loadavg | awk '{print $2}'; }
peak_mb() { awk '/peak memory footprint/{printf "%.1f", $1/1048576}' "$1"; }

run() { # run <side> <round> <command...>: one round under /usr/bin/time -l in its own HOME
  local side=$1 round=$2 home="$SCRATCH/$1-$2" before after peak flood host
  shift 2
  mkdir -p "$home/state"
  before=$(load)
  env -i HOME="$home" LOOMFOX_STATE_DIR="$home/state" PATH=/usr/bin:/bin TMPDIR=/tmp \
    /usr/bin/time -l "$@" > "$home/out.csv" 2> "$home/err"
  after=$(load)
  peak=$(peak_mb "$home/err")
  # Loomfox's app and host are two processes: their peaks are added.
  host=$(sed -n 's/.*host=\([0-9.]*\).*/\1/p' "$home/err")
  [ -n "$host" ] && peak=$(echo "$peak + $host" | bc)
  flood=$(sed -n 's/.*floods done in \([0-9.]*\) s/\1/p' "$home/err")
  tail -n +2 "$home/out.csv" | awk -F, -v OFS=, -v r="$round" '{$2=r; print}' >> "$PROBES"
  echo "$side,$round,$flood,$peak,$before,$after" >> "$RUNS"
}

echo "side,round,probe,active_floods,echo_ms" > "$PROBES"
echo "side,round,flood_s,peak_footprint_mb,load_before,load_after" > "$RUNS"
for round in $(seq 0 $((ROUNDS - 1))); do
  if [ $((round % 2)) -eq 0 ]; then
    run loomfox "$round" "$LF_BIN" 1; run js "$round" "$NODE" "$B/echo-flood/echo-flood.js" 1
  else
    run js "$round" "$NODE" "$B/echo-flood/echo-flood.js" 1; run loomfox "$round" "$LF_BIN" 1
  fi
done

# Percentiles (nearest rank) over the probes typed while all eight floods were running; flood
# throughput is 8 x 32 MiB over the median round; peak memory is the highest round's.
summary() {
  local stats rounds
  stats=$(awk -F, -v s="$1" '$1==s && $4==8 {print $5}' "$PROBES" | sort -n |
    awk 'function rank(p,  r) { r = int(NR * p); return r < NR * p ? r + 1 : r }
      {a[NR]=$1} END{printf "%d,%s,%s,%s", NR, a[rank(0.50)], a[rank(0.95)], a[NR]}')
  rounds=$(awk -F, -v s="$1" '$1==s {print $3, $4, $5}' "$RUNS" | sort -n |
    awk '{f[NR]=$1; if ($2>p) p=$2; l+=$3} END{m=f[int((NR+1)/2)]; printf "%s,%.0f,%s,%.1f", m, 256/m, p, l/NR}')
  echo "$1,$stats,$rounds"
}

{
  echo "side,probes_all_eight_flooding,p50_ms,p95_ms,max_ms,median_flood_s,flood_mib_per_s,peak_footprint_mb,mean_load_1m"
  summary loomfox
  summary js
} > "$OUT"
cat "$OUT"
