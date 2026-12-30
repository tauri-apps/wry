---
"wry": patch
---

Fix Android initialization script injection to preserve `script-src-attr`, honor
`script-src-elem` and the `default-src` fallback, and retain every policy in repeated
`Content-Security-Policy` headers. Use a fresh script nonce when `'unsafe-hashes'`
applies to the source list for injected scripts.
