---
tauri: "patch:bug"
---

Rerun the build script on Android when `WRY_ANDROID_PACKAGE`, `WRY_ANDROID_LIBRARY`, `WRY_ANDROID_KOTLIN_FILES_OUT_DIR`, `TAURI_ANDROID_PROJECT_PATH` or `TAURI_ANDROID_PACKAGE_UNESCAPED` changes, so a project sharing a target directory with another still gets its `TauriActivity.kt`.
