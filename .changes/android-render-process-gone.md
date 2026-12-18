---
"wry": minor
---

On Android, handle `WebViewClient.onRenderProcessGone` (API 26+) so renderer crashes or system kills do not terminate the host application process, and add `WebViewBuilderExtAndroid::with_on_render_process_gone_handler` with `RenderProcessGoneDetail` and `RendererPriority`.
