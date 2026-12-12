---
"tauri-bundler": "patch:bug"
---

When a signing command or certificate is configured, sign exactly the NSIS plugin DLLs embedded in the installer instead of a fixed list. The bundler first compiles an unsigned, uncompressed installer to find which plugins makensis embeds, signs those, and then compiles the final installer. This covers plugins pulled in by stock NSIS headers, such as `LangDLL.dll` (always embedded) and `UserInfo.dll` (embedded with `installMode: both`), which were previously shipped unsigned, as well as plugins called from installer hooks, such as `nsExec.dll`.
