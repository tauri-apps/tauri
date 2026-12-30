---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

Commands run outside of a Tauri project, or in an app that sets no version in `tauri.conf.json` or `Cargo.toml`, now fail with an error message instead of panicking, which aborted the process in release builds.
