---
"wry": minor
---

Update `jni` to 0.22. This changes the public Android API: `wry::prelude` and the `binding` exports now provide `Global`, `Env` and `EnvUnowned` instead of `GlobalRef` and `JNIEnv`, `Context::env` is now `&mut Env`, the closures passed to `JniHandle::exec` and `JniHandle::dispatch` take the new types, and `android_setup` takes `&mut Env` and a `Global<JObject<'static>>` activity.
