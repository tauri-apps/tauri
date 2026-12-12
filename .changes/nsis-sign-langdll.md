---
"tauri-bundler": "patch:bug"
---

Sign the NSIS `LangDLL.dll` plugin when code signing is configured. The installer template always embeds it, so it was shipping unsigned.
