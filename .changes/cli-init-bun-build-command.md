---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

`tauri init` now suggests `bun run build` instead of `bun build` as the `beforeBuildCommand` for Bun projects. `bun build` runs Bun's bundler instead of the `build` script and fails with "Missing entrypoints".
