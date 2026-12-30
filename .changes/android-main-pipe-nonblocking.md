---
"wry": patch
---

Avoid Android UI-thread deadlocks during activity destruction by making main-pipe wakeups non-blocking and releasing the IPC registry lock before invoking handlers.
