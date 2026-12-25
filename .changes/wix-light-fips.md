---
"tauri-bundler": patch:bug
---

Pass `-fips` to `light.exe` as well as `candle.exe` when `bundle.windows.wix.fipsCompliant` is enabled, so MSI bundling no longer fails at the Light step on FIPS-enabled machines.
