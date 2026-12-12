---
"tauri": patch:bug
---

Seal `IsMenuItem` for each runtime. A crate with its own runtime could implement `IsMenuItem<TheirRuntime>` for a built-in menu item such as `MenuItem<Wry>`, and that impl no longer compiles.
