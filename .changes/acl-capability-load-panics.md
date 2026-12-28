---
"tauri-utils": patch:bug
---

Fix panics when loading capability or permission files without an extension, or when filtering glob matches whose parent has no file name (e.g. `*.json`).
