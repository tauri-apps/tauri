---
tauri-utils: "patch:bug"
---

`build::update_android_manifest` now emits `cargo:rerun-if-env-changed=TAURI_ANDROID_PROJECT_PATH`, so a plugin build script that uses it reruns for each Android project sharing a target directory and still updates that project's `AndroidManifest.xml`.
