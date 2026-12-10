---
"tauri-utils": patch:bug
---

Write files in `write_if_changed` through a temporary file that is renamed over the destination, so a concurrent reader such as another compilation's `include_bytes!` can no longer read an empty or partially written file.
