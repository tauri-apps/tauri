---
"tauri": patch:bug
"tauri-utils": patch:bug
---

Fix `CspDirectiveSources::contains` for inline CSP source lists with a single source and avoid matching tokens that are only a prefix of a longer source.
