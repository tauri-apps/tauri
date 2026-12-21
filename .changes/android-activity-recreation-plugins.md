---
"tauri": "minor:bug"
---

On Android, avoid retaining the initial `Activity` in `Plugin`, `AppPlugin`, and `PathPlugin`, add `Plugin#onWebViewCreated` so plugins are notified when a WebView is created or recreated, and re-attach `AppPlugin`'s back button callback per live activity so back navigation and `onBackButtonPress` continue working after activity recreation.
