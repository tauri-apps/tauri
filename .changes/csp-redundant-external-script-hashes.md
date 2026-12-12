---
'tauri-codegen': patch:bug
---

Skip the per-file `script-src` hashes of bundled `.js`/`.mjs` assets when the configured CSP already allows every external script (`'self'` or `*` in `script-src`, or in `default-src` when `script-src` is absent). The hashes are redundant in that case and could push the `Content-Security-Policy` header past Apple WebKit's 16 KiB limit on code-split frontends, truncating the inline script hashes and leaving the app blank. Inline script hashes and nonces are preserved (fix #16442).