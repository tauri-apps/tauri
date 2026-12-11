---
"tauri-build": patch:bug
---

Stop linking the Windows resource into `cdylib` targets, which failed with `CVT1100: duplicate resource` when a dependency links its own resource into cdylibs. The resource is now linked into binaries and into the integration tests, examples and benches that exist, while on MSVC the application manifest is still embedded into every target through the linker so unit tests keep working.
