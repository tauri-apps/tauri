---
"tauri": "major:breaking"
---

Represent the synthetic `TAURI_CHANNEL`, `TAURI_REQUEST` and `TAURI_RESPONSE` Specta types with sealed, opaque bodies instead of structs. Each body is a distinct private opaque marker that cannot be named or constructed outside Tauri. The named types are unchanged: `TAURI_CHANNEL` still carries `TSend` as a generic so binding generators can render `Channel<TSend>`.

At the time we added these impls, opaque types didn't exist hence we didn't use them.

The minimum `specta` version is now `2.0.0-rc.28`, so opaque references are always available.
