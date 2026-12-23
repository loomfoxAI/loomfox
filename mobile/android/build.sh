#!/usr/bin/env bash
# Builds the debug APK. `./build.sh run` also installs and opens it on the connected device
# or emulator. Needs the Android SDK (platform 36), an NDK and a JDK 17 or newer.
# ANDROID_ABI picks the phone's ABI: arm64-v8a (the default, phones and Apple silicon emulators)
# or x86_64 (emulators on Intel and AMD machines, such as CI).
set -euo pipefail
cd "$(dirname "$0")"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
ndk="${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}"
bin="$(ls -d "$ndk"/toolchains/llvm/prebuilt/*/bin | head -1)"
abi="${ANDROID_ABI:-arm64-v8a}"
case "$abi" in
  arm64-v8a) triple=aarch64-linux-android ;;
  x86_64) triple=x86_64-linux-android ;;
  *) echo "ANDROID_ABI must be arm64-v8a or x86_64, not $abi" >&2; exit 1 ;;
esac
under="${triple//-/_}"
upper="$(echo "$under" | tr '[:lower:]' '[:upper:]')"
export "CARGO_TARGET_${upper}_LINKER=$bin/${triple}26-clang"
export "CC_${under}=$bin/${triple}26-clang" "CXX_${under}=$bin/${triple}26-clang++" "AR_${under}=$bin/llvm-ar"
cargo build --locked --target "$triple"

# One ABI at a time: a library left from another ABI would ship too.
rm -rf gradle/app/src/main/jniLibs
libs="gradle/app/src/main/jniLibs/$abi"
mkdir -p "$libs"
"$bin/llvm-strip" --strip-debug -o "$libs/libloomfox_android.so" "${CARGO_TARGET_DIR:-target}/$triple/debug/libloomfox_android.so"
gpui_mobile="$(dirname "$(cargo metadata --locked --format-version 1 --filter-platform "$triple" |
  python3 -c 'import json,sys; print(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"] == "gpui-mobile"))')")"
(cd gradle && ./gradlew --quiet assembleDebug -PgpuiMobile="$gpui_mobile" -Pabi="$abi")
apk=gradle/app/build/outputs/apk/debug/app-debug.apk
echo "Built $apk"
if [ "${1:-}" = run ]; then
  "$ANDROID_HOME/platform-tools/adb" install -r "$apk"
  "$ANDROID_HOME/platform-tools/adb" shell am start -n si.loomfox.mobile/dev.gpui.mobile.GpuiInputActivity
fi
