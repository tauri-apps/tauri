---
"tauri": "major:breaking"
---

Represent the synthetic `TAURI_CHANNEL`, `TAURI_REQUEST` and `TAURI_RESPONSE` Specta types with sealed, opaque bodies instead of structs. Each body is a distinct private opaque marker that cannot be named or constructed outside Tauri.

The `specta` feature now requires `specta` 2. Downstream frameworks supporting Tauri through Specta must be updated to support these new opaque types. This will give the frameworks more control over how they want to integrate with Tauri.
