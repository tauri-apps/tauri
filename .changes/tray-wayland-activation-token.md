---
"tauri": patch:bug
---

On Linux with the `linux-ksni` feature, a window shown or focused from a tray icon click now comes to the front on Wayland compositors that enforce focus-stealing prevention, such as KWin. Tauri hands the click's XDG activation token to GDK before emitting the click event.
