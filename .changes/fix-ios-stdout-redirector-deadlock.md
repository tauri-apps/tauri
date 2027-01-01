---
'tauri': 'patch:bug'
---

Fix a deadlock in iOS `StdoutRedirector` when `OS_ACTIVITY_DT_MODE` is set or when Xcode's `libLogRedirect.dylib` mirrors `os_log` output back to `STDERR_FILENO`.
