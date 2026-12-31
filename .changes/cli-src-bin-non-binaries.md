---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

Fix `tauri build` failing at the bundling step when `src/bin` contains something that is not a binary, such as a `.DS_Store` file or a folder with shared modules.
