---
"tauri-cli": minor:perf
"@tauri-apps/cli": minor:perf
---

Tauri CLI will now build Android `cdylib` or Apple `staticlib` directly through `cargo rustc` instead of `cargo build`.

New app templates no longer build both native libraries on desktop. Existing apps can remove the standard `crate-type = ["staticlib", "cdylib", "rlib"]` line from `[lib]` to speed up builds with this CLI.

This improves the incremental build time by ~40% for a minimal tauri app.
