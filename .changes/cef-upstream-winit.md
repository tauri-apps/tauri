---
"tauri-runtime-cef": patch:deps
---

Switch from the `tauri-winit` fork to upstream `winit` 0.31.0-beta.5, with the GTK 4 backend on Linux now provided by the published `winit-gtk4` 0.1 crate. Apps that use the native window and event types of `Cef::on_window_event` must depend on `winit = "=0.31.0-beta.5"` instead of `tauri-winit`.
