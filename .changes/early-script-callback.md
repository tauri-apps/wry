---
"wry": patch
---

On macOS, iOS and Linux, call the callback of `WebView::evaluate_script_with_callback` when the script is evaluated before the first page load. It was dropped without an error.
