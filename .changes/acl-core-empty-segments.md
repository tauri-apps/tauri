---
"tauri-utils": patch:bug
---

Reject empty segments in core permission identifiers such as `core::default` instead of accepting them and returning a prefix with a trailing colon.
