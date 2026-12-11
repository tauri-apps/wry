---
"wry": patch:feat
---

Add `WebViewBuilder::with_navigation_request_handler`, a navigation handler that receives a `NavigationRequest` with the URL, the `NavigationKind` (link, form submission, back/forward, reload...) and, where the platform reports them, whether the navigation was user initiated, an HTTP redirect, and targets the main frame. It shares its slot with `with_navigation_handler`: the last call wins. On Android, the Kotlin client calls the new `Rust.shouldOverrideRequest` JNI entry; `Rust.shouldOverride` is unchanged.
