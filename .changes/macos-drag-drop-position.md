---
"wry": patch
---

On macOS, report drag and drop positions relative to the top-left of the page. Positions were offset by the title bar height when the webview extends under the title bar (a window with a full-size content view), and were wrong for child webviews and while Web Inspector was docked.
