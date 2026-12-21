#!/usr/bin/env bash
# Builds the app for the iOS Simulator, then installs and opens it on the booted simulator.
# Boot one first, e.g. `xcrun simctl boot "iPhone 17 Pro" && open -a Simulator`.
# SIMULATOR=<udid> picks one when several are booted.
set -euo pipefail
cd "$(dirname "$0")"
IPHONEOS_DEPLOYMENT_TARGET=15.0 cargo build --locked --target aarch64-apple-ios-sim
target="${CARGO_TARGET_DIR:-target}"
app="$target/Loomfox.app"
device="${SIMULATOR:-booted}"
rm -rf "$app" && mkdir -p "$app"
cp "$target/aarch64-apple-ios-sim/debug/loomfox_ios" app/Info.plist "$app/"
codesign --force --sign - "$app"
xcrun simctl install "$device" "$app"
xcrun simctl launch --terminate-running-process "$device" si.loomfox.mobile
