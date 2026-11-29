// Copyright 2020-2023 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use http::{
  Request,
  header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderName, HeaderValue},
};
use jni::{
  JavaVM, Outcome,
  errors::{Result as JniResult, ThrowRuntimeExAndDefault},
  jni_sig, jni_str,
};
// `android_fn!` names its environment argument `JNIEnv`.
pub use jni::{
  self, Env, EnvUnowned, EnvUnowned as JNIEnv,
  objects::{Global, JClass, JMap, JObject, JObjectArray, JString},
  sys::{jboolean, jint, jobject, jstring},
};
pub use ndk;
use ndk::looper::{FdEvent, ThreadLooper};
use std::os::fd::{AsFd, AsRawFd};

use super::{
  ASSET_LOADER_DOMAIN, CUSTOM_PROTOCOL_HOSTS, EVAL_CALLBACKS, IPC, ON_LOAD_HANDLER,
  PERMISSION_HANDLER, REQUEST_HANDLER, TITLE_CHANGE_HANDLER, URL_LOADING_OVERRIDE,
  main_pipe::{MAIN_PIPE, MainPipe, jvalue_to_string},
};

use crate::{PageLoadEvent, PermissionKind, PermissionResponse};

#[macro_export]
macro_rules! android_binding {
  ($domain:ident, $package:ident) => {
    ::wry::android_binding!($domain, $package, ::wry)
  };
  // use imported `android_setup` just to force the import path to use `wry::{}`
  // as the macro breaks without braces
  ($domain:ident, $package:ident, $wry:path) => {{
    use $wry::{android_setup as _, prelude::*};

    android_fn!($domain, $package, Rust, onFirstActivityCreateWry, []);
    android_fn!(
      $domain,
      $package,
      Rust,
      onWebviewDestroy,
      [JObject, JString]
    );

    android_fn!(
      $domain,
      $package,
      Rust,
      handleRequest,
      [JString, JObject, jboolean],
      jobject
    );
    android_fn!(
      $domain,
      $package,
      Rust,
      assetLoaderDomain,
      [JString],
      jstring
    );
    android_fn!(
      $domain,
      $package,
      Rust,
      customProtocolHosts,
      [JString],
      jobject
    );
    android_fn!(
      $domain,
      $package,
      Rust,
      shouldOverride,
      [JString, JString],
      jboolean
    );
    android_fn!($domain, $package, Rust, onEval, [JString, jint, JString]);
    android_fn!($domain, $package, Rust, onPageLoading, [JString, JString]);
    android_fn!($domain, $package, Rust, onPageLoaded, [JString, JString]);
    android_fn!($domain, $package, Rust, ipc, [JString, JString, JString]);
    android_fn!(
      $domain,
      $package,
      Rust,
      handleReceivedTitle,
      [JString, JString],
    );
    android_fn!(
      $domain,
      $package,
      RustWebChromeClient,
      onPermissionRequestNative,
      [JString, JString],
      jint
    );
    android_fn!(
      $domain,
      $package,
      RustWebChromeClient,
      onGeolocationPermissionRequestNative,
      [JString, JString],
      jboolean
    );
  }};
}

/// Runs `f` with the [`Env`] of a native method call.
///
/// A JNI error is traced and the default value of `T` is returned.
fn with_env<'local, T: Default>(
  env: &mut EnvUnowned<'local>,
  f: impl FnOnce(&mut Env<'local>) -> JniResult<T>,
) -> T {
  match env.with_env_no_catch(f).into_outcome() {
    Outcome::Ok(value) => value,
    Outcome::Err(_e) => {
      #[cfg(feature = "tracing")]
      tracing::warn!("JNI call failed: {_e}");
      T::default()
    }
    Outcome::Panic(payload) => std::panic::resume_unwind(payload),
  }
}

fn handle_request<'local>(
  env: &mut Env<'local>,
  webview_id: JString,
  request: JObject,
  is_document_start_script_enabled: jboolean,
) -> JniResult<JObject<'local>> {
  let webview_id = webview_id.try_to_string(env)?;
  let webview_id = webview_id.as_str();

  let Some(handler) = REQUEST_HANDLER
    .lock()
    .unwrap()
    .get(webview_id)
    .map(|handler| handler.handler.clone())
  else {
    return Ok(JObject::null());
  };

  #[cfg(feature = "tracing")]
  let span =
    tracing::info_span!(parent: None, "wry::custom_protocol::handle", uri = tracing::field::Empty)
      .entered();

  let mut request_builder = Request::builder();

  let uri = env
    .call_method(
      &request,
      jni_str!("getUrl"),
      jni_sig!("()Landroid/net/Uri;"),
      &[],
    )?
    .l()?;
  let url = env
    .call_method(
      &uri,
      jni_str!("toString"),
      jni_sig!("()Ljava/lang/String;"),
      &[],
    )
    .and_then(|v| jvalue_to_string(env, v))?;

  #[cfg(feature = "tracing")]
  span.record("uri", &url);

  request_builder = request_builder.uri(&url);

  let method = env
    .call_method(
      &request,
      jni_str!("getMethod"),
      jni_sig!("()Ljava/lang/String;"),
      &[],
    )
    .and_then(|v| jvalue_to_string(env, v))?;
  request_builder = request_builder.method(method.as_str());

  let request_headers = env
    .call_method(
      &request,
      jni_str!("getRequestHeaders"),
      jni_sig!("()Ljava/util/Map;"),
      &[],
    )?
    .l()?;
  let request_headers = env.cast_local::<JMap>(request_headers)?;
  let mut iter = request_headers.iter(env)?;
  while let Some(entry) = iter.next(env)? {
    let header = entry.key(env)?;
    let header = env.cast_local::<JString>(header)?;
    let value = entry.value(env)?;
    let value = env.cast_local::<JString>(value)?;
    let header = header.try_to_string(env)?;
    let value = value.try_to_string(env)?;
    if let (Ok(header), Ok(value)) = (
      HeaderName::from_bytes(header.as_bytes()),
      HeaderValue::from_bytes(value.as_bytes()),
    ) {
      request_builder = request_builder.header(header, value);
    }
  }

  let final_request = match request_builder.body(Vec::new()) {
    Ok(req) => req,
    Err(_e) => {
      #[cfg(feature = "tracing")]
      tracing::warn!("Failed to build response: {_e}");
      return Ok(JObject::null());
    }
  };

  let response = {
    #[cfg(feature = "tracing")]
    let _span = tracing::info_span!("wry::custom_protocol::call_handler").entered();
    handler(webview_id, final_request, is_document_start_script_enabled)
  };
  let Some(response) = response else {
    return Ok(JObject::null());
  };
  let status = response.status();
  let status_code = status.as_u16() as i32;
  let status_err = if status_code < 100 {
    Some("Status code can't be less than 100")
  } else if status_code > 599 {
    Some("statusCode can't be greater than 599.")
  } else if status_code > 299 && status_code < 400 {
    Some("statusCode can't be in the [300, 399] range.")
  } else {
    None
  };
  if let Some(_err) = status_err {
    #[cfg(feature = "tracing")]
    tracing::warn!("{_err}");
    return Ok(JObject::null());
  }

  let reason_phrase = status.canonical_reason().unwrap_or("OK");
  let (mime_type, encoding) = if let Some(content_type) = response.headers().get(CONTENT_TYPE) {
    let content_type = content_type.to_str().unwrap().trim();
    let mut s = content_type.split(';');
    let mime_type = s.next().unwrap().trim();
    let mut encoding = None;
    for token in s {
      let token = token.trim();
      if token.starts_with("charset=") {
        encoding.replace(token.split('=').nth(1).unwrap());
        break;
      }
    }
    (
      env.new_string(mime_type)?,
      if let Some(encoding) = encoding {
        env.new_string(encoding)?
      } else {
        JString::null()
      },
    )
  } else {
    (JString::null(), JString::null())
  };

  let headers = response.headers();
  let obj = env.new_object(jni_str!("java/util/HashMap"), jni_sig!("()V"), &[])?;
  let response_headers = {
    let headers_map = env.cast_local::<JMap>(obj)?;
    for (name, value) in headers.iter() {
      // WebResourceResponse will automatically generate Content-Type and
      // Content-Length headers so we should skip them to avoid duplication.
      if name == CONTENT_TYPE || name == CONTENT_LENGTH {
        continue;
      }
      let key = env.new_string(name)?;
      let value = env.new_string(value.to_str().unwrap_or_default())?;
      headers_map.put(env, &key, &value)?;
    }
    headers_map
  };

  let bytes = response.body();

  let byte_array = env.byte_array_from_slice(bytes)?;
  let stream = env.new_object(
    jni_str!("java/io/ByteArrayInputStream"),
    jni_sig!("([B)V"),
    &[(&byte_array).into()],
  )?;

  let reason_phrase = env.new_string(reason_phrase)?;

  let web_resource_response = env.new_object(
        jni_str!("android/webkit/WebResourceResponse"),
        jni_sig!("(Ljava/lang/String;Ljava/lang/String;ILjava/lang/String;Ljava/util/Map;Ljava/io/InputStream;)V"),
        &[(&mime_type).into(), (&encoding).into(), status_code.into(), (&reason_phrase).into(), (&response_headers).into(), (&stream).into()],
      )?;

  Ok(web_resource_response)
}

#[allow(non_snake_case)]
pub unsafe fn onFirstActivityCreateWry(mut env: JNIEnv, _: JClass) {
  // Running in `with_env` makes `JavaVM::singleton` available to the looper callback.
  env
    .with_env_no_catch(|_| -> JniResult<()> {
      let looper = ThreadLooper::for_thread().unwrap();

      looper
        .add_fd_with_callback(MAIN_PIPE[0].as_fd(), FdEvent::INPUT, move |fd, _event| {
          let mut buf = [0u8];
          if unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len()) }
            == buf.len() as libc::ssize_t
          {
            // unregister itself on errors
            JavaVM::singleton()
              .and_then(|vm| vm.attach_current_thread(|env| MainPipe { env }.recv()))
              .is_ok()
          } else {
            // unregister itself
            false
          }
        })
        .unwrap();
      Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>();
}

#[allow(non_snake_case)]
pub unsafe fn onWebviewDestroy(mut env: JNIEnv, _: JClass, activity: JObject, webview_id: JString) {
  env
    .with_env_no_catch(|env| -> JniResult<()> {
      let activity_id = env
        .call_method(&activity, jni_str!("getId"), jni_sig!("()I"), &[])?
        .i()?;

      let webview_id = webview_id.try_to_string(env)?;

      let is_changing_configurations = env
        .call_method(
          &activity,
          jni_str!("isChangingConfigurations"),
          jni_sig!("()Z"),
          &[],
        )?
        .z()?;

      super::MainPipe::send(
        activity_id,
        super::WebViewMessage::OnDestroy {
          activity_id,
          webview_id,
          is_changing_configurations,
        },
      );
      Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>();
}

#[allow(non_snake_case)]
pub unsafe fn handleRequest(
  mut env: JNIEnv,
  _: JClass,
  webview_id: JString,
  request: JObject,
  is_document_start_script_enabled: jboolean,
) -> jobject {
  with_env(&mut env, |env| {
    handle_request(env, webview_id, request, is_document_start_script_enabled)
  })
  .as_raw()
}

#[allow(non_snake_case)]
pub unsafe fn shouldOverride(
  mut env: JNIEnv,
  _: JClass,
  webview_id: JString,
  url: JString,
) -> jboolean {
  with_env(&mut env, |env| {
    let url = url.try_to_string(env)?;
    let webview_id = webview_id.try_to_string(env)?;

    Ok(
      URL_LOADING_OVERRIDE
        .lock()
        .unwrap()
        .get(&webview_id)
        // We negate the result of the function because the logic for the android
        // client is different from how the navigation_handler is defined.
        //
        // https://developer.android.com/reference/android/webkit/WebViewClient#shouldOverrideUrlLoading(android.webkit.WebView,%20android.webkit.WebResourceRequest)
        .map(|f| !(f.handler)(url))
        .unwrap_or_default(),
    )
  })
}

#[allow(non_snake_case)]
pub unsafe fn onEval(mut env: JNIEnv, _: JClass, _webview_id: JString, id: jint, result: JString) {
  with_env(&mut env, |env| {
    let result = result.try_to_string(env)?;
    if let Some(cb) = EVAL_CALLBACKS
      .get_or_init(Default::default)
      .lock()
      .unwrap()
      .remove(&id)
    {
      cb(result);
    }
    Ok(())
  })
}

pub unsafe fn ipc(mut env: JNIEnv, _: JClass, webview_id: JString, url: JString, body: JString) {
  with_env(&mut env, |env| {
    let url = url.try_to_string(env)?;
    let body = body.try_to_string(env)?;
    let webview_id = webview_id.try_to_string(env)?;

    #[cfg(feature = "tracing")]
    let _span = tracing::info_span!(parent: None, "wry::ipc::handle").entered();

    if let Some(ipc) = IPC.lock().unwrap().get(&webview_id) {
      match Request::builder().uri(url).body(body) {
        Ok(request) => (ipc.handler)(request),
        Err(_error) => {
          #[cfg(feature = "tracing")]
          tracing::warn!("WebView received invalid IPC request: {_error}")
        }
      }
    }
    Ok(())
  })
}

#[allow(non_snake_case)]
pub unsafe fn handleReceivedTitle(mut env: JNIEnv, _: JClass, webview_id: JString, title: JString) {
  with_env(&mut env, |env| {
    let title = title.try_to_string(env)?;
    let webview_id = webview_id.try_to_string(env)?;
    if let Some(title_handler) = TITLE_CHANGE_HANDLER.lock().unwrap().get(&webview_id) {
      (title_handler.handler)(title)
    }
    Ok(())
  })
}

#[allow(non_snake_case)]
pub unsafe fn assetLoaderDomain(mut env: JNIEnv, _: JClass, webview_id: JString) -> jstring {
  with_env(&mut env, |env| {
    let webview_id = webview_id.try_to_string(env)?;
    let asset_loader_domain = ASSET_LOADER_DOMAIN.lock().unwrap();
    match asset_loader_domain.get(&webview_id) {
      Some(domain) => env.new_string(domain),
      None => Ok(JString::null()),
    }
  })
  .as_raw()
}

#[allow(non_snake_case)]
pub unsafe fn customProtocolHosts(mut env: JNIEnv, _: JClass, webview_id: JString) -> jobject {
  with_env(&mut env, |env| {
    let webview_id = webview_id.try_to_string(env)?;
    let custom_protocol_hosts = CUSTOM_PROTOCOL_HOSTS.lock().unwrap();
    let Some(hosts) = custom_protocol_hosts.get(&webview_id) else {
      return Ok(JObject::null());
    };
    let array = JObjectArray::<JString>::new(env, hosts.len(), JString::null())?;
    for (i, host) in hosts.iter().enumerate() {
      let host = env.new_string(host)?;
      array.set_element(env, i, &host)?;
    }
    Ok(array.into())
  })
  .as_raw()
}

#[allow(non_snake_case)]
pub unsafe fn onPageLoading(mut env: JNIEnv, _: JClass, webview_id: JString, url: JString) {
  with_env(&mut env, |env| {
    let url = url.try_to_string(env)?;
    let webview_id = webview_id.try_to_string(env)?;
    if let Some(on_load) = ON_LOAD_HANDLER.lock().unwrap().get(&webview_id) {
      (on_load.handler)(PageLoadEvent::Started, url)
    }
    Ok(())
  })
}

#[allow(non_snake_case)]
pub unsafe fn onPageLoaded(mut env: JNIEnv, _: JClass, webview_id: JString, url: JString) {
  with_env(&mut env, |env| {
    let url = url.try_to_string(env)?;
    let webview_id = webview_id.try_to_string(env)?;
    if let Some(on_load) = ON_LOAD_HANDLER.lock().unwrap().get(&webview_id) {
      (on_load.handler)(PageLoadEvent::Finished, url)
    }
    Ok(())
  })
}

const ANDROID_PERMISSION_REQUEST_DEFAULT: jint = 0;
const ANDROID_PERMISSION_REQUEST_ALLOW: jint = 1;
const ANDROID_PERMISSION_REQUEST_DENY: jint = 2;

/// Returns `ANDROID_PERMISSION_REQUEST_DEFAULT | ANDROID_PERMISSION_REQUEST_ALLOW | ANDROID_PERMISSION_REQUEST_DENY`
#[allow(non_snake_case)]
pub unsafe fn onPermissionRequestNative(
  mut env: JNIEnv,
  _: JClass,
  webview_id: JString,
  resource: JString,
) -> jint {
  with_env(&mut env, |env| {
    let webview_id = webview_id.try_to_string(env)?;
    let permission_handlers = PERMISSION_HANDLER.lock().unwrap();
    let Some(handler) = permission_handlers.get(&webview_id) else {
      return Ok(ANDROID_PERMISSION_REQUEST_DEFAULT);
    };

    let resource_str = resource.try_to_string(env)?;

    let kind = match resource_str.as_str() {
      "android.webkit.resource.AUDIO_CAPTURE" => PermissionKind::Microphone,
      "android.webkit.resource.VIDEO_CAPTURE" => PermissionKind::Camera,
      "android.webkit.resource.PROTECTED_MEDIA_ID" => PermissionKind::MediaKeySystemAccess,
      "android.webkit.resource.MIDI_SYSEX" => PermissionKind::Midi,
      _ => PermissionKind::Other,
    };

    Ok(match (handler.handler)(kind) {
      PermissionResponse::Default => ANDROID_PERMISSION_REQUEST_DEFAULT,
      PermissionResponse::Allow => ANDROID_PERMISSION_REQUEST_ALLOW,
      PermissionResponse::Deny => ANDROID_PERMISSION_REQUEST_DENY,
    })
  })
}

/// Returns true to deny geolocation.
///
/// Returns false to let Kotlin continue with Android's normal runtime permission flow.
#[allow(non_snake_case)]
pub unsafe fn onGeolocationPermissionRequestNative(
  mut env: JNIEnv,
  _: JClass,
  webview_id: JString,
  _origin: JString,
) -> jboolean {
  with_env(&mut env, |env| {
    let webview_id = webview_id.try_to_string(env)?;
    let permission_handlers = PERMISSION_HANDLER.lock().unwrap();
    let Some(handler) = permission_handlers.get(&webview_id) else {
      return Ok(false);
    };

    Ok(matches!(
      (handler.handler)(PermissionKind::Geolocation),
      PermissionResponse::Deny
    ))
  })
}
