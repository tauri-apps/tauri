---
'tauri-bundler': 'patch:bug'
---

Fixed AppImage bundling failing with appimagetool's AppDir permission check, which refused the AppRun's 0770 mode.
