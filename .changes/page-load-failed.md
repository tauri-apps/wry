---
"wry": minor
---

**Breaking change:** Add `PageLoadEvent::Failed(LoadError)`, emitted by `WebViewBuilder::with_on_page_load_handler` instead of `PageLoadEvent::Finished` when a page could not be loaded (no network, unknown host, TLS error...), with the URL that failed. `PageLoadEvent` is now `#[non_exhaustive]`.
