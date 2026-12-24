---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

Fix signing failing with `Invalid symbol 10` when the updater private key, given as a file or in an environment variable, ends with a newline.
