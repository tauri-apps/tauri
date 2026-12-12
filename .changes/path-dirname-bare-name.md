---
tauri: patch:bug
---

Fix `path.dirname` returning an empty string for a bare file name such as `dirname('file.txt')`. It now returns `.` like Node.js.
