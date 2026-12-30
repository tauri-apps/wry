---
"wry": patch
---

On macOS and iOS, read a custom protocol request's streamed body to its end, in 1 MiB chunks instead of 128 bytes, and fail the request if the stream reports an error.
