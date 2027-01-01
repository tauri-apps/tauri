---
"tauri-runtime-wry": "patch:bug"
---

Fix a Windows main-thread deadlock when `WebviewWrapper::drop` runs inside another webview's creation message pump while `WebContextStore` is locked.
