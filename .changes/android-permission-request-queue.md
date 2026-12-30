---
"wry": patch
---

On Android, run runtime permission requests one at a time. A second request (for example a camera prompt while a geolocation prompt is showing) replaced the first request's listener: the system cancelled the second launch, and the first request's result was then delivered to the already-answered second request, crashing the app with `IllegalStateException: Either grant() or deny() has been already called`.
