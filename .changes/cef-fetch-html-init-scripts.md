---
"tauri-runtime-cef": patch:bug
---

Initialization scripts are now injected only into HTML documents loaded into a frame. HTML that the page requests with `fetch()` or `XMLHttpRequest` from a custom protocol is returned as served, instead of being rewritten with the scripts in its head.
