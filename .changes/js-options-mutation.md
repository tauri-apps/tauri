---
"@tauri-apps/api": patch:bug
---

Do not mutate the options object passed to menu items, menus, and `TrayIcon.new`, so options can be reused and frozen objects do not throw.
