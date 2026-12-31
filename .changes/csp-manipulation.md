---
"tauri-utils": "minor:enhance"
"tauri-plugin": "patch:enhance"
"tauri-cli": "minor:enhance"
"tauri": "minor:enhance"
"tauri-build": "minor:enhance"
"tauri-macros": "minor:enhance"
"tauri-codegen": "minor:enhance"
---

Add the `csp-manipulation` feature to control automatic nonce and hash injection for embedded assets. The CLI enables it on `tauri` and `tauri-build` when `csp` or `devCsp` is configured. Apps built directly with Cargo should enable it on both dependencies when using CSP. Apps without CSP can skip compiling the HTML parser through the new `tauri-utils/build-core` feature. The `isolation` feature always enables it. Disabling it preserves the configured CSP header.
