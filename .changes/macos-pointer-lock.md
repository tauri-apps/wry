---
"wry": patch
---

On macOS, handle WKWebView pointer lock requests (`_webViewDidRequestPointerLock:completionHandler:`) and route them through `permission_handler` with `PermissionKind::PointerLock`.
