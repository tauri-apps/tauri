---
"tauri-driver": patch:bug
---

Wait for the native WebDriver server to accept connections before starting the intermediary server, fixing a race where clients could connect and send commands before the native driver was ready.
