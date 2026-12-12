---
"tauri": patch:perf
---

On Android and Windows (Chromium-based WebViews), deliver JSON channel messages smaller than 64 KiB through `eval` instead of a fetch request, up from 8 KiB. On Android this also applies to command responses. Other platforms keep the 8 KiB threshold.
