---
"tauri-bundler": "patch:bug"
---

Fix NSIS bundling failing with `macro "NSISCOMCALL" requires 4 parameter(s)` when `productName` contains an apostrophe, such as `Bob's App`.
