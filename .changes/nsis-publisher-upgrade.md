---
"tauri-bundler": "patch:bug"
---

Fix NSIS upgrades failing with "Error launching installer" after changing `bundle.publisher` and preserve the previous installation location by deriving it from the registered uninstaller path.
