---
tauri: "patch:bug"
---

Fix a deadlock when a background thread calls `Manager::get_focused_window` while the main thread accesses the window list.
