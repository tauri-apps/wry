---
"wry": patch
---

Fix `delete_cookie` doesn't work for cookies with leading dot in the domain. `set_cookie` now preserves the leading dot in the domain.
