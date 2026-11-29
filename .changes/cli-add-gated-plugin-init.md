---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

`tauri add` now puts the init code of a desktop-only or mobile-only plugin behind `#[cfg(desktop)]` or `#[cfg(mobile)]`, matching the target-specific dependency it adds. Before, the plugin was added to the builder chain unconditionally, so the app failed to compile on the other platforms.
