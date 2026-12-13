---
'tauri-runtime-cef': 'patch:bug'
---

Fixed CEF windows having an empty X11 `WM_CLASS` on Linux: GTK4 no longer derives the program name from `argv[0]` the way GTK3 did, so the runtime now defaults it to the binary name unless the application already set one with `glib::set_prgname`. Window managers can target the application by class again.
