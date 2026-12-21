# Loomfox for phones

Two separate projects. Each is its own cargo workspace with its own lockfile, so each can use the
GPUI version its platform needs. Neither is part of the desktop workspace.

| Project | GPUI backend | Run it |
|---|---|---|
| `ios/` | GPUI's own iOS backend (`gpui_platform_ios`) | `ios/run-simulator.sh` |
| `android/` | [gpui-mobile](https://github.com/itsbalamurali/gpui-mobile) (Apache-2.0 option) | `android/build.sh run` |

Both only show a launch screen for now. The phone link they will use is in
[docs/BRIDGE.md](../docs/BRIDGE.md).
