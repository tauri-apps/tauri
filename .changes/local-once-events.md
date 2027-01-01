---
"@tauri-apps/api": patch:bug
---

Make `once` remove its handler after the first local event (such as `tauri://created`), make local `unlisten` calls idempotent so calling one twice cannot remove another listener, and snapshot the listener list while emitting local events so removing a listener during dispatch does not skip the next one.
