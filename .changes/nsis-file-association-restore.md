---
"tauri-bundler": patch:bug
---

Fix NSIS `APP_ASSOCIATE` / `APP_ASSOCIATE_EX` / `APP_UNASSOCIATE` file association handling to preserve the original backup across reinstalls, avoid overwriting another program's association on uninstall, remove the `<class>_backup` value, and clean up empty default values and extension keys.
