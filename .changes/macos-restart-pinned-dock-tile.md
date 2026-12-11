---
"tauri": patch:bug
---

On macOS, `restart` now waits for the app to exit before relaunching it, so the new instance keeps the app's pinned Dock tile instead of showing up on a second one.
