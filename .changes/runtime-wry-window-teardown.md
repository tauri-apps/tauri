---
tauri: "patch:bug"
tauri-runtime-wry: "patch:bug"
---

Fix a panic when native callbacks access windows during window or webview teardown, for example when WebView2 closes a controller on Windows.
