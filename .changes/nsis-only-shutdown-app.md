---
"tauri-bundler": "patch:bug"
'tauri-cli': 'patch:bug'
'@tauri-apps/cli': 'patch:bug'
---

On Windows, the NSIS installer now only tries to shutsdown processes matching the app's executable path through Restart Manager.
