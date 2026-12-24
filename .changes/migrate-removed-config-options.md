---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

`tauri migrate` now migrates the v1 options `windows > fileDropEnabled`, `bundle > windows > wix > skipWebviewInstall` and `bundle > rpm > license` to their v2 equivalents instead of leaving them in place, which made the migrated config fail to parse.
