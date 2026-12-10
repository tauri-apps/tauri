---
'tauri-build': 'patch:bug'
---

Fix Windows builds failing with `CVT1100: duplicate resource` when a dependency ships its own embedded resource: the version info and icon are no longer linked into cdylibs, only into binaries, tests, examples and benches, while the application manifest is still linked into every target so unit tests keep working.
