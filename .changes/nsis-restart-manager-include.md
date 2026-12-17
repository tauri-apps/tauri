---
"tauri-bundler": "patch:bug"
---

Fix a compilation error in custom NSIS templates that use `utils.nsh` or `process.nsh` without explicitly including `Win\RestartManager.nsh`.
