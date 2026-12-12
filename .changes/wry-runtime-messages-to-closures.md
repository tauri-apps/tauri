---
'tauri-runtime-wry': 'minor:breaking'
---

The Wry runtime now dispatches webview, application, and event-loop target operations through main-thread closures. This changes the public Rust API of `tauri-runtime-wry`.

- Removed the public `WebviewMessage`, `ApplicationMessage`, and `EventLoopWindowTargetMessage` enums.
- Removed `Message::Webview`, `Message::Application`, `Message::EventLoopWindowTarget`, and the macOS-only `Message::SetActivationPolicy` and `Message::SetDockVisibility` variants.
- Removed `Message::CreateWebview`, `Message::CreateWindow`, and `Message::CreateRawWindow`, along with the public `CreateWebviewClosure`, `CreateWindowClosure`, and `CreateWebviewOptions` types.
- Added `Message::TaskWithEventLoop` for closures that receive the event-loop target and window store.
- Webview notifications formerly wrapped in `Message::Webview` now use `Message::WebviewEvent(window_id, webview_id, event)` or `Message::SynthesizedWindowEvent(window_id, event)`. Update direct message construction and pattern matches to use the new variants.
