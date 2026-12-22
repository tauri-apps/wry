---
"wry": patch
---

On Android, remove and destroy the activity's `RustWebView` in `WryActivity.onDestroy`, drop queued IPC messages from destroyed webviews, and clear the stored webview reference for the destroyed activity so recreated activities do not leak or keep running the old page.
