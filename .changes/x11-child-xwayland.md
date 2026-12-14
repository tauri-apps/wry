---
"wry": patch
---

Fix X11 child WebView creation and teardown on XWayland by validating the GDK
backend, synchronizing newly created X11 child windows before GDK adopts them,
and handling child destruction without aborting on an already-destroyed XID.
