---
'tauri-cli': 'minor:feat'
---

Support an optional `src-tauri/AndroidManifest.xml` overlay. The Android manifest merger applies it to the generated application manifest before `tauri android build`, `dev`, or `run` invokes the app's Gradle build. `tauri android init` also prepares the merged manifest for Android Studio.

The overlay can add entries such as permissions and intent filters or use Android merge markers such as `tools:node` and `tools:replace` to change existing entries. Declare `xmlns:tools="http://schemas.android.com/tools"` when using those markers. Omit `package` to use the app's configured Android namespace and match `.MainActivity` by its `android:name`.

If you build directly from Android Studio or with `gradlew`, run `tauri android init` after first adding the overlay to install the Gradle hook. Once installed, Gradle recreates a missing merged manifest and refreshes it after scheduled Rust build tasks, so the packaged manifest includes updates from build scripts such as file association intent filters. Overlays require the default Gradle main manifest path, `app/src/main/AndroidManifest.xml`.
