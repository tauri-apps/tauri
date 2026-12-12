---
"tauri": minor:feat
"tauri-runtime": minor:feat
"tauri-runtime-wry": minor:feat
---

Add `WindowBuilder::nonactivating_panel` and `WebviewWindowBuilder::nonactivating_panel` on macOS to create the window as a nonactivating `NSPanel`: clicking it or typing into it doesn't activate the application, so the application the user is in stays active.
