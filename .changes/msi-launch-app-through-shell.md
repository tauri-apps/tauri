---
"tauri-bundler": "patch:bug"
---

Fix the app launched by the MSI installer after install or update inheriting Windows Installer's redirection trust, which made symlinks and junctions created by the user fail to traverse with `os error 448` in the app and its child processes. The installer now launches the app through the desktop shell, giving it the user's own token like a Start menu launch, and falls back to a direct launch when no shell is running.