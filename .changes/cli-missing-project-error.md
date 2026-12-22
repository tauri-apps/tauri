---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

Commands run outside of a Tauri project now fail with an error message instead of panicking, which aborted the process in release builds.
