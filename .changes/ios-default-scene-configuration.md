---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

Inject a default `UIWindowSceneSessionRoleApplication` entry referencing `TaoSceneDelegate` when an iOS `Info.plist` declares `UIApplicationSceneManifest` with a missing or empty `UISceneConfigurations` / `UIWindowSceneSessionRoleApplication`, fixing a launch crash on the iOS 27 SDK.
