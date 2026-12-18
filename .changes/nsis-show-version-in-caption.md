---
"tauri-bundler": "minor:feat"
"tauri-cli": "minor:feat"
"@tauri-apps/cli": "minor:feat"
"tauri-utils": "minor:feat"
---

Added `bundle > windows > nsis > showVersionInCaption` option to show the app version after the product name in the title bar of the NSIS installer and uninstaller, for example `My App 1.2.3 Setup` instead of `My App Setup`.

Notes:

- For `tauri-bundler` lib users, the `NsisSettings` now has a new field `show_version_in_caption` which can be a breaking change
