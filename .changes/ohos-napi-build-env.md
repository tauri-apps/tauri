---
"tauri-build": "patch:bug"
---

Run the `napi-build-ohos` setup based on the target environment of the crate being built instead of the host build of `tauri-build`, so cross-compiling to OpenHarmony from a non-OpenHarmony host prepares the build correctly.
