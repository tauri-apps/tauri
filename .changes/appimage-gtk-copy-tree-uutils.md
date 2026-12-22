---
"tauri-bundler": patch:bug
---

Fix AppImage GTK plugin `copy_tree` failing on `uutils/coreutils` (`<= 0.13.0`) when passing absolute paths to `cp --parents`.
