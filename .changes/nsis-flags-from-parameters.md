---
"tauri-bundler": "patch:bug"
---

Fix NSIS installers and uninstallers interpreting unquoted executable paths with forward slashes as command line flags, which could skip the license page or unexpectedly launch the app.
