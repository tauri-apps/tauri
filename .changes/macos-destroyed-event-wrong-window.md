---
tauri: "patch:bug"
tauri-runtime-wry: "patch:bug"
---

On macOS, fix a new window being removed by the `Destroyed` event of a window that was destroyed right before it was created.
