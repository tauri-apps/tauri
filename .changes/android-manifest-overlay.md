---
'tauri-cli': 'minor:feat'
---

Support an optional `src-tauri/AndroidManifest.xml` overlay. The Android manifest merger applies it to the generated application manifest before `tauri android build`, `dev`, or `run` invokes the app's Gradle build. `tauri android init` also prepares the merged manifest for Android Studio.

The overlay can add entries such as permissions and intent filters or use Android merge markers such as `tools:node` and `tools:replace` to change existing entries. Declare `xmlns:tools="http://schemas.android.com/tools"` when using those markers. Omit `package` to use the app's configured Android namespace and match `.MainActivity` by its `android:name`.

If you build directly from Android Studio or with `gradlew`, rerun `tauri android init` after editing the overlay or base manifest to refresh the merged manifest.
