---
"wry": minor
---

**Breaking change:** The `WebViewBuilder::with_navigation_handler` closure now takes a `NavigationRequest` instead of the URL as a `String`. Use `request.url` for the URL. The request also has the `NavigationKind` (link, form submission, back/forward, reload...) and, where the platform reports them, whether the navigation was user initiated, an HTTP redirect, and targets the main frame. On Android, the Kotlin client calls the new `Rust.shouldOverrideRequest` JNI entry; `Rust.shouldOverride` is unchanged.
