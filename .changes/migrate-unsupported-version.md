---
"tauri-cli": patch:bug
---

Return an error in `tauri migrate` for unsupported major versions and dotless v2 prerelease versions instead of silently succeeding or reporting the project as already on v2 stable.
