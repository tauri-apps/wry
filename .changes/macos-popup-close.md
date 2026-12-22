---
"wry": patch
---

On macOS, implement `WKUIDelegate::webViewDidClose:` and attach the UI delegate to `NewWindowResponse::Allow` popups so `window.close()` closes popup and top-level windows (and removes child webviews without closing the host window).
