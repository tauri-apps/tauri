---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

Fix `tauri permission add` and `tauri permission rm`, also used by `tauri add` and `tauri remove`, not updating capability files that contain a list of capabilities or that declare permissions as TOML tables (`[[permissions]]`). `tauri add` now prints a warning when it cannot add the permission of the plugin.
