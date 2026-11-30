---
'tauri-bundler': 'patch:bug'
---

Fix AppImage bundling deleting the AppImages of other apps in the same Cargo workspace: scope the AppDir, AppImage, intermediate tools directory and deb staging directory to the app being bundled instead of deleting the whole `bundle/appimage` directory and sharing `bundle/appimage_deb`, so bundling one app leaves other apps alone and two apps can bundle at the same time.
