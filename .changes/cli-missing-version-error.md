---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

Building an app that sets no version in `tauri.conf.json` or `Cargo.toml` now fails with an error message instead of panicking.
