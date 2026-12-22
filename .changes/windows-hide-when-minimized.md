---
"wry": patch
---

On Windows, hide a webview that fills its host window while that window is minimized, so the page reports `hidden` and stops rendering, and show it again on restore unless it was hidden with `set_visible`.
