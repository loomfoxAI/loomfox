#!/usr/bin/env bash
# Runs the app with GPUI hot reloading: edit a view's render code, save, and the running window
# redraws with the change in a second or two, keeping its state.
# Usage: scripts/dev-hot.sh [--real-data] [extra `dx serve` arguments]
#
# It needs the Dioxus CLI at the version of the `subsecond` crate GPUI pins (0.7.10):
#   cargo binstall dioxus-cli@0.7.10 -y   (or: cargo install dioxus-cli --version 0.7.10 --locked)
# It always runs $HOME/.cargo/bin/dx: Homebrew's `dx` is Deno's, a different program.
#
# This is a debug build with the `hot-reload` feature, started by `dx serve --hot-patch`. Release
# builds never hot reload: GPUI only turns it on with debug assertions.
#
# By default the app keeps its data in a dev folder, LOOMFOX_DEV_DIR (~/.loomfox-dev):
# LOOMFOX_ROOT, LOOMFOX_STATE_DIR and LOOMFOX_HOST_DIR all point inside it, so a dev session
# never reads or writes ~/loomfox and never touches the session host of the Loomfox you have
# installed. --real-data leaves those variables as they are, so the dev app uses your real
# Loomfox folder and session host; quit the installed Loomfox first.
# The dev app's session host outlives the app, as it is meant to; in the dev folder this script
# stops it when dx exits.
set -euo pipefail
cd "$(dirname "$0")/.."

DX="$HOME/.cargo/bin/dx"
DX_VERSION="0.7.10"
if [[ ! -x "$DX" ]] || [[ "$("$DX" --version 2>/dev/null)" != *" $DX_VERSION "* ]]; then
  echo "Hot reload needs the Dioxus CLI $DX_VERSION at $DX. Install it with:" >&2
  echo "  cargo binstall dioxus-cli@$DX_VERSION -y" >&2
  echo "  (or: cargo install dioxus-cli --version $DX_VERSION --locked)" >&2
  exit 1
fi

REAL_DATA=
if [[ "${1:-}" == "--real-data" ]]; then
  REAL_DATA=yes
  shift
fi
if [[ -z "$REAL_DATA" ]]; then
  DEV_DIR="${LOOMFOX_DEV_DIR:-$HOME/.loomfox-dev}"
  mkdir -p "$DEV_DIR/root" "$DEV_DIR/state" "$DEV_DIR/host"
  chmod 700 "$DEV_DIR"
  export LOOMFOX_ROOT="$DEV_DIR/root" LOOMFOX_STATE_DIR="$DEV_DIR/state" LOOMFOX_HOST_DIR="$DEV_DIR/host"
  echo "Dev data in $DEV_DIR (--real-data to use your real Loomfox folder)." >&2
fi

case "$(uname -s)" in
  Darwin) PLATFORM=macos ;;
  Linux) PLATFORM=linux ;;
  *) PLATFORM=windows ;;
esac

if [[ -z "$REAL_DATA" ]]; then
  stop_dev_host() {
    local pid
    pid="$(cat "$LOOMFOX_HOST_DIR/host.pid" 2>/dev/null || true)"
    if [[ -n "$pid" ]] && ps -o command= -p "$pid" 2>/dev/null | grep -q "session-host"; then
      kill "$pid" 2>/dev/null || true
    fi
  }
  trap stop_dev_host EXIT
fi

"$DX" serve --hot-patch --platform "$PLATFORM" \
  --package loomfox-app --bin loomfox-app --features hot-reload \
  --open false "$@"
