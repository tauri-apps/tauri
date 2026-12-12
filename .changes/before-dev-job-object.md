---
"tauri-cli": patch:bug
"@tauri-apps/cli": patch:bug
---

Terminate the Windows `beforeDevCommand` process tree with a job object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) instead of PowerShell parent-PID traversal, so `kill_before_dev_process` can no longer kill unrelated processes (e.g. the Windows Shell and user services) when a PID is reused.