---
"wry": patch
---

On Android, treat an interrupted runtime permission request as not granted. `RequestMultiplePermissions` returns an empty map when the permission dialog is closed without a result (for example, a new intent to a `singleTask` activity), and the empty map was treated as "all granted", so the webview was handed media capture without the OS permission.
