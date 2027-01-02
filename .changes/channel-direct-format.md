---
"tauri": patch:perf
---

Reduce allocations when sending small JSON and raw byte messages through a `Channel` to JavaScript.
