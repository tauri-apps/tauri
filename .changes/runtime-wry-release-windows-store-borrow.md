---
"tauri-runtime-wry": patch:bug
---

Fix a `RefCell already mutably borrowed` panic on Windows when a window is destroyed, closed, reparented or changes theme while another window message touches the window store: windows and webviews are now dropped, and native calls are made, after the store borrow ends.
