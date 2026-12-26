# Loomfox for phones

Two separate projects. Each is its own cargo workspace with its own lockfile, so each can use the
GPUI version its platform needs. Neither is part of the desktop workspace.

| Project | GPUI backend | Run it |
|---|---|---|
| `ios/` | GPUI's own iOS backend (`gpui_platform_ios`) | `ios/run-simulator.sh` |
| `android/` | [gpui-mobile](https://github.com/itsbalamurali/gpui-mobile) (Apache-2.0 option) | `android/build.sh run` |

Both draw with hyuskui's iOS and Android components, copied in at hyuskui v0.0.18 with
`cargo hyuskui add` (`src/ios`, `src/android`, `src/ui`, `touch.rs`). Loomfox's edits on top of
them are marked `Loomfox:`; carry them over when copying in a newer release. Each app installs its
haptics backend at launch: UIKit's feedback generators on iOS (`src/ios/haptics.rs`, through objc2
rather than hyuskui's Swift file), and hyuskui's `HyuskuiHaptics` Java class on Android.

Both only show a launch screen for now. The phone link they will use is in
[docs/BRIDGE.md](../docs/BRIDGE.md).

## Android screen tests

`android/ci/screens.py` opens the Android app in an emulator and walks its v1 screens against a
made-up computer: pairing (can't reach, expired, paired), Needs you (the list, a command, the risky
command, the folder, the question), Chats (the company sheet, the list, a DM with
its proposal card and what a task waits for, a channel post), Tasks (the list and a task), task
channels, task controls (a tap as the page appears does nothing, the status picker moves a task to
In review, a task whose words hide a character shows its code and has no Start), archived channels, Settings and offline. It saves a
screenshot of each screen. CI runs it on every pull request (the "Android (emulator screens)" job in
`.github/workflows/android-screens.yml`), and the screenshots are the run's `android-screens`
artifact.

Run it locally the same way, with one emulator booted (Android Studio's, or
`emulator -avd <name>`):

```sh
python3 mobile/android/ci/screens.py
```

- It builds the debug APK for the emulator's ABI (`ANDROID_ABI=x86_64` or `arm64-v8a` for
  `android/build.sh`), and the `phone_fixture` example of `loomfox-bridge`. Pass `--apk` and
  `--fixture` to use ones already built.
- Screenshots go to `android/ci/out` (`--out` to change). With more than one emulator, set
  `ANDROID_SERIAL`.
- The fixture runs with HOME and LOOMFOX_STATE_DIR in a scratch folder, on a free port, and the
  app reaches it through `adb reverse`. No agent runs.
- The script reinstalls the app, so the emulator's paired computers are lost.

How it reads the screen:

- GPUI draws text without accessibility nodes, so `uiautomator dump` sees an empty window.
- Debug builds write what each frame shows to `files/test-screen` (`android/src/probe.rs`): the
  screen's id, its words, and where its buttons, rows and cards are. Release builds compile none
  of it.
- The script waits on that file, with a time limit, and taps the places it gives.
- Pairing uses the debug-only code file (`android/src/scan.rs`), since the emulator's camera can't
  see a QR code.

What it can't check:

- A real camera scan, and real alerts on a lock screen: these need a phone.
- Android's Back key. After a field has been typed in, the emulator's Back goes to the field's
  input view and the page stays. So the script uses the on-screen back buttons there. Check Back on
  a phone.

## iOS screen tests

`ios/ci/screens.py` is the iPhone twin of the Android script: it opens the app in the iOS
Simulator and walks the same v1 screens against the same made-up computer, with the same checks,
and saves a screenshot of each screen. It borrows the Android script's helpers. CI runs it when the
iOS app, the bridge or either screen script changes (the "iOS (simulator screens)" job in
`.github/workflows/ios-screens.yml`), and the screenshots are the run's `ios-screens` artifact.

Run it locally on a Mac with Xcode, with at most one simulator booted:

```sh
python3 mobile/ios/ci/screens.py
```

- It builds the debug app for the Simulator (bundled as `ios/run-simulator.sh` does) and the
  `phone_fixture` example of `loomfox-bridge`. Pass `--app` and `--fixture` to use ones already
  built.
- It uses the booted simulator, else boots the newest iPhone. With more than one booted, pass
  `--udid` or set `SIMULATOR`.
- Screenshots go to `ios/ci/out` (`--out` to change).
- The fixture runs with HOME and LOOMFOX_STATE_DIR in a scratch folder and a bare PATH, on a free
  port. The Simulator shares the Mac's network, so the app reaches it on 127.0.0.1. No agent runs.
- The script reinstalls the app and resets the simulator's Keychain, so its paired computers are
  lost.

How it reads the screen and taps:

- Debug builds write what each frame shows to `Library/test-screen` in the app's data container
  (`ios/src/probe.rs`), in the Android format: the screen's id, its words, and where its buttons,
  rows and cards are.
- `xcrun simctl` has no taps, so the script writes commands to `Library/test-command` and the app
  plays them through GPUI as touches, scrolls and typed text. The pairing code goes the same way,
  since the Simulator has no camera.
- Release builds compile none of it.

What it can't check:

- A real camera scan, real alerts on a lock screen, the on-screen keyboard and swipe gestures (the
  edge swipe back): these need a phone.
