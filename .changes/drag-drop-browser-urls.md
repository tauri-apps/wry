---
"wry": patch
---

On Windows and macOS, dragging a link, image or tab from a browser into the webview now reports its URL in `DragDropEvent::Enter` and `DragDropEvent::Drop`, as Linux already did. Drags that contain files are reported as before.
