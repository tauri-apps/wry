---
"wry": patch
---

On Linux (WebKitGTK), dispatch asynchronous custom protocol responses at `glib::Priority::HIGH` instead of `DEFAULT_IDLE` so they are not starved while CSS animations or other higher-priority main-loop sources are active.
