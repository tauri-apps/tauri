---
"tauri-bundler": "patch:bug"
---

Cache the MSI bundler's WebView2 bootstrapper and offline installer in the shared tools directory instead of the per-build `wix` output directory, and write cached WebView2 installers atomically so interrupted downloads cannot leave corrupt cache entries.
