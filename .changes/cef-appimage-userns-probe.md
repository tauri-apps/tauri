---
"tauri-runtime-cef": patch:bug
---

Keep Chromium's sandbox in an AppImage when user namespaces were allowed for the application itself, such as by an AppArmor profile granting `userns`. `SandboxPolicy::Auto` used to drop the sandbox whenever `kernel.apparmor_restrict_unprivileged_userns` was 1. Now it first tries to create a user namespace, and keeps the sandbox when that works.
