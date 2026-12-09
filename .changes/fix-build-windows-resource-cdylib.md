---
'tauri-build': 'patch:bug'
---

Fix Windows builds failing with `CVT1100: duplicate resource` when a dependency ships its own embedded resource: the application resource is no longer linked into cdylibs, only into binaries, tests, examples and benches.
