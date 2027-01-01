---
"tauri": patch:bug
---

Fix `window.__TAURI_INTERNALS__.invoke('plugin:event|unlisten', { event: 'some-event', eventId: id })` can unlisten events from another webview.
