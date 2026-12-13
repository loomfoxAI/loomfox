#!/usr/bin/env bash
# Builds Loomfox in release mode and assembles target/release/Loomfox.app.
# Usage: scripts/bundle-macos.sh [--install]   (--install copies it to /Applications and links
# ~/.local/bin/loomfox to the CLI inside it)
#
# The bundle holds the app (Contents/MacOS/loomfox-app) and the `loomfox` CLI
# (Contents/Resources/bin/loomfox). Contents/MacOS/loomfox links to the CLI: sessions started
# by builds from before the CLI run `…/MacOS/loomfox hook`, which the CLI answers.
#
# The build id `version+sha[.dirty]` goes into the binary (LOOMFOX_BUILD_ID, see crates/loomfox-host/build.rs)
# and into Info.plist as CFBundleVersion. Installing over a running Loomfox is fine: the running
# app notices the new build id within 30 s and shows "Update Available"; Update relaunches it.
# Nothing here stops the session host: the app swaps a host of another build for its own at a
# quiet moment (loomfox_host::upgrade), and the sessions resume in place.
#
# Progress goes to ~/Library/Application Support/Loomfox/update.json (LOOMFOX_UPDATE_STATUS to
# move it; the cargo log is update.log next to it), which a running Loomfox shows in its card:
# building (with a bar), bundling, installing, then ready, or failed.
# LOOMFOX_BUNDLE_OUT=dir builds the bundle there instead of target/release;
# LOOMFOX_INSTALL_DIR=dir installs there instead of /Applications, and LOOMFOX_BIN_DIR=dir links
# the CLI there instead of ~/.local/bin (both for testing). CARGO_TARGET_DIR is honoured.
# LOOMFOX_RELEASE=1 (scripts/release-macos.sh) leaves this checkout's path out of the bundle.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

STATUS="${LOOMFOX_UPDATE_STATUS:-$HOME/Library/Application Support/Loomfox/update.json}"
LOG="$(dirname "$STATUS")/update.log"
mkdir -p "$(dirname "$STATUS")"
chmod 700 "$(dirname "$STATUS")"
# LOOMFOX_CARGO_TARGET=x86_64-apple-darwin builds for Intel Macs (cross-compiled on Apple Silicon).
CARGO_TARGET_ARGS=()
[[ -n "${LOOMFOX_CARGO_TARGET:-}" ]] && CARGO_TARGET_ARGS=(--target "$LOOMFOX_CARGO_TARGET")
BUILT="${CARGO_TARGET_DIR:-target}/${LOOMFOX_CARGO_TARGET:+$LOOMFOX_CARGO_TARGET/}release"
OUT="${LOOMFOX_BUNDLE_OUT:-$BUILT}"
mkdir -p "$OUT"
APP="$(cd "$OUT" && pwd)/Loomfox.app"
INSTALL=$([[ "${1:-}" == "--install" ]] && echo yes || true)
DEST="${LOOMFOX_INSTALL_DIR:-/Applications}/Loomfox.app"
TARGET=$([[ -n "$INSTALL" ]] && echo "$DEST" || echo "$APP")
status() { python3 scripts/update-status.py write "$STATUS" "$1" "$2" "$3" "$4" "${LOOMFOX_BUILD_ID:-}" "$TARGET"; }
# The card shows only the crate being compiled or, on failure, the first error line.
first_error() { grep -m1 -E '^error' "$LOG" 2>/dev/null || echo "The build failed."; }
trap 'status failed 0 0 "$(first_error)"' ERR

VERSION=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="loomfox-app"))')
SHA=$(git rev-parse --short=7 HEAD)
DIRTY=$([[ -n "$(git status --porcelain --untracked-files=no)" ]] && echo .dirty || true)
export LOOMFOX_BUILD_ID="${VERSION}+${SHA}${DIRTY}"
BUILD_TIME=$(date -u +%Y-%m-%dT%H:%M:%SZ)
# Where the app finds release notes in git; a release for others has no checkout to point at.
SOURCE_KEY=$([[ -n "${LOOMFOX_RELEASE:-}" ]] || echo "<key>LoomfoxSourceDir</key><string>$(pwd)</string>")
: > "$LOG" && chmod 600 "$LOG"
status building 0 0 ""
cargo build --release ${CARGO_TARGET_ARGS[@]+"${CARGO_TARGET_ARGS[@]}"} -p loomfox-app -p loomfox --message-format=json-render-diagnostics 2>>"$LOG" \
  | python3 scripts/update-status.py cargo "$STATUS" "$LOG" "$LOOMFOX_BUILD_ID" "$TARGET"

status bundling 0 0 ""
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/bin"
cp "$BUILT/loomfox-app" "$APP/Contents/MacOS/loomfox-app"
cp "$BUILT/loomfox" "$APP/Contents/Resources/bin/loomfox"
ln -s ../Resources/bin/loomfox "$APP/Contents/MacOS/loomfox"
cp app/assets/icon/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
# Release notes for when the repo isn't around: the last 20 commit subjects.
{ echo "## Recent changes"; echo; git log -20 --format='- %h %s'; } > "$APP/Contents/Resources/RELEASE_NOTES.md"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Loomfox</string>
  <key>CFBundleDisplayName</key><string>Loomfox</string>
  <key>CFBundleIdentifier</key><string>si.loomfox.app</string>
  <key>CFBundleExecutable</key><string>loomfox-app</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${LOOMFOX_BUILD_ID}</string>
  <key>LoomfoxBuildTime</key><string>${BUILD_TIME}</string>
  ${SOURCE_KEY}
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>© 2026 Loomfox</string>
  <key>NSDocumentsFolderUsageDescription</key><string>Loomfox's bots work in project folders you choose, which can be in Documents.</string>
  <key>NSDesktopFolderUsageDescription</key><string>Loomfox's bots work in project folders you choose, which can be on the Desktop.</string>
  <key>NSDownloadsFolderUsageDescription</key><string>Loomfox's bots work in project folders you choose, which can be in Downloads.</string>
  <key>NSRemovableVolumesUsageDescription</key><string>Loomfox's bots work in project folders you choose, which can be on a removable drive.</string>
  <key>NSNetworkVolumesUsageDescription</key><string>Loomfox's bots work in project folders you choose, which can be on a network drive.</string>
  <key>NSFileProviderDomainUsageDescription</key><string>Loomfox's bots work in project folders you choose, which can be in iCloud Drive or another synced folder.</string>
</dict>
</plist>
PLIST

# Ad-hoc signature by default, so it runs locally on Apple Silicon. LOOMFOX_SIGN_IDENTITY (a
# "Developer ID Application" identity, set by scripts/release-macos.sh) signs with the hardened
# runtime and a timestamp instead, which notarization requires. The CLI first: the app's
# signature seals the bundle with it inside.
SIGN="${LOOMFOX_SIGN_IDENTITY:--}"
SIGN_FLAGS=()
[[ "$SIGN" != "-" ]] && SIGN_FLAGS=(--options runtime --timestamp)
codesign --force ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} --sign "$SIGN" "$APP/Contents/Resources/bin/loomfox"
codesign --force ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} --sign "$SIGN" "$APP"
codesign --verify --deep --strict "$APP"
echo "Built $APP ($LOOMFOX_BUILD_ID)"

if [[ -n "$INSTALL" ]]; then
  # Over a running Loomfox too: it keeps running from the old files and offers to relaunch.
  # Copied next to it first, so the old bundle is swapped out in one step.
  status installing 0 0 ""
  rm -rf "$DEST.new"
  cp -R "$APP" "$DEST.new"
  rm -rf "$DEST"
  mv "$DEST.new" "$DEST"
  echo "Installed $DEST"
  # The CLI on the PATH: a link into the installed bundle, so updates carry it along. Made by
  # the CLI itself (`loomfox setup cli`, the same code as the app's setup), which honours
  # LOOMFOX_BIN_DIR, repairs a stale link and never replaces a file that isn't a link.
  "$DEST/Contents/Resources/bin/loomfox" setup cli --target "$DEST/Contents/Resources/bin/loomfox" \
    || echo "Left the loomfox command alone (see above)."
fi
status ready 1 1 ""

