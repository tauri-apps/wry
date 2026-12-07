---
"wry": patch
---

On Windows, ignore web messages that are not strings instead of returning an error from the `WebMessageReceived` handler, so handlers registered by the application after wry's still receive them (for example a `postMessageWithAdditionalObjects` call with an object message).
