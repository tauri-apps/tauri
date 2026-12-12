---
'tauri-cli': 'patch:bug'
'@tauri-apps/cli': 'patch:bug'
---

Fix the Node.js CLI crashing with `SIGSEGV` on Node 26 when running `--version`, `--help` or with usage errors: clap no longer exits the process on the napi worker thread, the exit code is returned to Node.js instead and `tauri.js` exits with it on the main thread.
