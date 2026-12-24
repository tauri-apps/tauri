---
tauri: "patch:bug"
---

Fix a deadlock registering a menu or tray icon event listener from inside another one, for example building a `TrayIconBuilder` that uses `on_menu_event` in `AppHandle::on_menu_event`.
