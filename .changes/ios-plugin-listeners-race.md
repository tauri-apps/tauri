---
tauri: patch:bug
---

Fix a data race on iOS when a plugin triggers an event while a listener is being registered or removed.
