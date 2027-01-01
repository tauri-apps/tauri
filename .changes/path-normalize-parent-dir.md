---
tauri: patch:bug
---

Fix `path.normalize` and `path.join` dropping leading `..` segments of relative paths (`join('..', 'a')` returned `a`), and `path.normalize` turning `./` into `/` and `/` into `//`. Both now match Node.js.
