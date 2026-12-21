#!/usr/bin/env bash
# Builds the debug APK. `./build.sh run` also installs and opens it on the connected device
# or emulator. Needs the Android SDK (platform 36), an NDK and a JDK 17 or newer.
set -euo pipefail
cd "$(dirname "$0")"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
ndk="${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}"
bin="$(ls -d "$ndk"/toolchains/llvm/prebuilt/*/bin | head -1)"
triple=aarch64-linux-android
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/${triple}26-clang"
export CC_aarch64_linux_android="$bin/${triple}26-clang" CXX_aarch64_linux_android="$bin/${triple}26-clang++"
export AR_aarch64_linux_android="$bin/llvm-ar"
cargo build --locked --target "$triple"

libs=gradle/app/src/main/jniLibs/arm64-v8a
mkdir -p "$libs"
"$bin/llvm-strip" --strip-debug -o "$libs/libloomfox_android.so" "${CARGO_TARGET_DIR:-target}/$triple/debug/libloomfox_android.so"
gpui_mobile="$(dirname "$(cargo metadata --locked --format-version 1 --filter-platform "$triple" |
  python3 -c 'import json,sys; print(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"] == "gpui-mobile"))')")"
(cd gradle && ./gradlew --quiet assembleDebug -PgpuiMobile="$gpui_mobile")
apk=gradle/app/build/outputs/apk/debug/app-debug.apk
echo "Built $apk"
if [ "${1:-}" = run ]; then
  "$ANDROID_HOME/platform-tools/adb" install -r "$apk"
  "$ANDROID_HOME/platform-tools/adb" shell am start -n si.loomfox.mobile/dev.gpui.mobile.GpuiInputActivity
fi
