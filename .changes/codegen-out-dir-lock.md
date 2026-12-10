---
"tauri-codegen": patch:bug
"tauri": patch:bug
---

Fix `cargo test` sometimes embedding an empty window icon or `include_image!` icon when the binary and its test harness compile in parallel.
