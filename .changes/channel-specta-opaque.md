---
"tauri": "major:breaking"
---

Represent the synthetic `TAURI_CHANNEL`, `TAURI_REQUEST` and `TAURI_RESPONSE` Specta types with sealed, opaque bodies instead of structs. Each body is a distinct private opaque marker that cannot be named or constructed outside Tauri. The named types are unchanged: `TAURI_CHANNEL` still carries `TSend` as a generic so binding generators can render `Channel<TSend>`.

The `specta` feature now requires `specta` 2. Exporters can't render these opaque bodies, so integrations that export Specta types themselves must recognize the three stand-ins by name and drop their bodies, as `tauri-specta` 2 does.

The `FunctionArg` impls for `State`, `AppHandle`, `Window`, `Webview` and `WebviewWindow` are removed. `specta` 2 deprecates `FunctionArg` and only keeps it for Tauri v2, and `tauri-specta` 2 no longer uses it. The `specta` feature no longer enables `specta`'s `function` feature; crates that still need that deprecated shim must enable it themselves.
