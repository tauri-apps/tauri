---
"tauri": patch:perf
---

On Android and Windows (Chromium-based WebViews), deliver JSON channel messages smaller than 64 KiB through `eval` instead of a fetch request, up from 8 KiB, and raw channel messages smaller than 16 KiB, up from 1 KiB. On Android this also applies to command responses. Other platforms keep the 8 KiB and 1 KiB thresholds.
