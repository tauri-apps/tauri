---
"tauri": major:breaking
"tauri-utils": major:breaking
---

Remote capabilities now use `UrlScope` for IPC authorization. URL scopes use glob matching by default, where `*` matches within one path segment and `**` matches nested paths. Enable the `url-pattern` Cargo feature to use the URLPattern standard.

Rust callers constructing `ExecutionContext::Remote` now pass a `UrlScope`. The deprecated `RemoteUrlPattern` alias has been removed, and `tauri_utils::url::UrlPattern` requires the `url-pattern` feature.
