---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

Fix the iOS build failing with `Arch specified by Xcode was invalid. 1 isn't a known arch` when the `FORCE_COLOR` environment variable is set (e.g. `FORCE_COLOR=1`) while generating or building the Xcode project. The generated build script no longer passes `${FORCE_COLOR}` to `tauri ios xcode-script`.
