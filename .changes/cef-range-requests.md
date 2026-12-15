---
"tauri-runtime-cef": patch:bug
---

Serve `Range` requests to custom protocols past the first byte. CEF skips to the requested offset in the body the protocol handler returned, and the resource handler did not implement that skip, so every such request failed with `ERR_REQUEST_RANGE_NOT_SATISFIABLE`, breaking media seeking. The handler now skips within the body, starting from the `Content-Range` of a partial response, and reports the length of the body it delivers.
