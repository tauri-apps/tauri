---
"tauri-utils": minor:feat
"tauri-codegen": patch:bug
"tauri-build": patch:bug
---

Add `tauri_utils::config::parse::read_from_path` and use it in `tauri-codegen` and `tauri-build` so custom config file names (for example `tauri.python.conf.json`) are respected instead of falling back to `tauri.conf.json`, and ensure `tauri-build` honors `CodegenContext::config_path` consistently.
