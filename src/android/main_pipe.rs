// Copyright 2020-2023 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use crate::{Error, InitializationScript, RGBA};
use crossbeam_channel::*;
use jni::{
  Env, JValueOwned, JavaVM,
  errors::Result as JniResult,
  jni_sig, jni_str,
  objects::{Global, JMap, JObject, JObjectArray, JString},
  signature::RuntimeMethodSignature,
};
use std::{
  collections::BTreeMap,
  os::unix::prelude::*,
  sync::{Arc, LazyLock, Mutex},
};

use super::{EVAL_CALLBACKS, EVAL_ID_GENERATOR, EvalCallback, WebviewId, find_class};

pub type ActivityId = i32;

static CHANNEL: LazyLock<(
  Sender<(ActivityId, WebViewMessage)>,
  Receiver<(ActivityId, WebViewMessage)>,
)> = LazyLock::new(|| bounded(8));
pub static MAIN_PIPE: LazyLock<[OwnedFd; 2]> = LazyLock::new(|| {
  let mut pipe: [RawFd; 2] = Default::default();
  unsafe { libc::pipe(pipe.as_mut_ptr()) };
  unsafe { pipe.map(|fd| OwnedFd::from_raw_fd(fd)) }
});

type GlobalObject = Arc<Global<JObject<'static>>>;

#[derive(Clone)]
pub struct ActivityProxy {
  pub activity: GlobalObject,
  pub window_manager: GlobalObject,
  pub webview: Option<GlobalObject>,
}

impl ActivityProxy {
  pub fn new(activity: GlobalObject, window_manager: GlobalObject) -> Self {
    Self {
      activity,
      window_manager,
      webview: None,
    }
  }
}

static ACTIVITY_PROXY: LazyLock<Mutex<BTreeMap<ActivityId, ActivityProxy>>> =
  LazyLock::new(|| Mutex::new(BTreeMap::new()));

pub fn activity_proxy(id: ActivityId) -> Option<ActivityProxy> {
  ACTIVITY_PROXY.lock().unwrap().get(&id).cloned()
}

fn remove_activity_proxy(id: ActivityId) {
  ACTIVITY_PROXY.lock().unwrap().remove(&id);
}

pub fn register_activity_proxy(
  id: ActivityId,
  activity: Global<JObject<'static>>,
  window_manager: Global<JObject<'static>>,
) {
  let mut activity_proxy = ACTIVITY_PROXY.lock().unwrap();
  let activity = Arc::new(activity);
  let window_manager = Arc::new(window_manager);
  if let Some(proxy) = activity_proxy.get_mut(&id) {
    proxy.activity = activity;
    proxy.window_manager = window_manager;
  } else {
    let proxy = ActivityProxy::new(activity, window_manager);
    activity_proxy.insert(id, proxy);
  }
}

/// `window_manager` is a raw `jobject` that stays valid for the whole call.
pub fn activity_id_for_window_manager(window_manager: jni::sys::jobject) -> Option<ActivityId> {
  let vm = JavaVM::singleton().unwrap();
  for (activity_id, proxy) in ACTIVITY_PROXY.lock().unwrap().iter() {
    let equals = vm
      .attach_current_thread(|env| {
        let window_manager = unsafe { JObject::from_raw(env, window_manager) };
        env
          .call_method(
            proxy.window_manager.as_obj(),
            jni_str!("equals"),
            jni_sig!("(Ljava/lang/Object;)Z"),
            &[(&window_manager).into()],
          )?
          .z()
      })
      .unwrap_or_default();
    if equals {
      return Some(*activity_id);
    }
  }
  None
}

pub fn first_activity_id() -> Option<ActivityId> {
  ACTIVITY_PROXY.lock().unwrap().keys().next().cloned()
}

pub fn get_webview(activity_id: ActivityId) -> Option<GlobalObject> {
  ACTIVITY_PROXY
    .lock()
    .unwrap()
    .get(&activity_id)?
    .webview
    .as_ref()
    .cloned()
}

pub struct MainPipe<'a, 'b> {
  pub env: &'a mut Env<'b>,
}

impl MainPipe<'_, '_> {
  pub(crate) fn send(activity_id: ActivityId, message: WebViewMessage) {
    const BYTE: [u8; 1] = [0];
    if CHANNEL.0.send((activity_id, message)).is_ok() {
      unsafe {
        libc::write(
          MAIN_PIPE[1].as_raw_fd(),
          BYTE.as_ptr() as *const _,
          BYTE.len(),
        )
      };
    }
  }

  pub fn recv(&mut self) -> JniResult<()> {
    let package = super::PACKAGE.get().unwrap();
    while let Ok((activity_id, message)) = CHANNEL.1.try_recv() {
      self.handle_message(package, activity_id, message)?;
    }
    Ok(())
  }

  fn handle_message(
    &mut self,
    package: &str,
    activity_id: ActivityId,
    message: WebViewMessage,
  ) -> JniResult<()> {
    match message {
      WebViewMessage::CreateWebView(attrs) => {
        let Some(ActivityProxy { activity, .. }) = activity_proxy(activity_id) else {
          #[cfg(debug_assertions)]
          eprintln!("no activity found for activity id: {}", activity_id);
          return Ok(());
        };
        let CreateWebViewAttributes {
          url,
          html,
          #[cfg(any(debug_assertions, feature = "devtools"))]
          devtools,
          transparent,
          background_color,
          headers,
          on_webview_created,
          autoplay,
          user_agent,
          initialization_scripts,
          id,
          javascript_disabled,
          ..
        } = attrs;

        let activity = activity.as_obj();
        let empty_script = self.env.new_string("")?;
        let initialization_scripts_array =
          JObjectArray::<JString>::new(self.env, initialization_scripts.len(), &empty_script)?;
        for (i, init_script) in initialization_scripts.into_iter().enumerate() {
          let script = JString::from_str(self.env, init_script.script)?;
          initialization_scripts_array.set_element(self.env, i, &script)?;
        }
        let id = self.env.new_string(id)?;
        // Create webview
        let rust_webview_class = find_class(self.env, activity, format!("{package}/RustWebView"))?;
        let webview = self.env.new_object(
          &rust_webview_class,
          jni_sig!("(Landroid/content/Context;[Ljava/lang/String;Ljava/lang/String;)V"),
          &[
            activity.into(),
            (&initialization_scripts_array).into(),
            (&id).into(),
          ],
        )?;
        // get settings
        let web_settings = self
          .env
          .call_method(
            &webview,
            jni_str!("getSettings"),
            jni_sig!("()Landroid/webkit/WebSettings;"),
            &[],
          )?
          .l()?;
        // set media autoplay
        self.env.call_method(
          &web_settings,
          jni_str!("setMediaPlaybackRequiresUserGesture"),
          jni_sig!("(Z)V"),
          &[(!autoplay).into()],
        )?;
        // set user-agent
        if let Some(user_agent) = user_agent {
          let user_agent = self.env.new_string(user_agent)?;
          self.env.call_method(
            &web_settings,
            jni_str!("setUserAgentString"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[(&user_agent).into()],
          )?;
        }

        // disable javascript
        if javascript_disabled {
          self.env.call_method(
            &web_settings,
            jni_str!("setJavaScriptEnabled"),
            jni_sig!("(Z)V"),
            &[false.into()],
          )?;
        }

        let webview_class_name = format!("{package}/RustWebView");
        self.env.call_method(
          activity,
          jni_str!("setWebView"),
          RuntimeMethodSignature::from_str(format!("(L{webview_class_name};)V"))?
            .method_signature(),
          &[(&webview).into()],
        )?;
        // Navigation
        if let Some(u) = url {
          if let Ok(url) = self.env.new_string(u) {
            load_url(self.env, &webview, &url, headers, true)?;
          }
        } else if let Some(h) = html {
          if let Ok(html) = self.env.new_string(h) {
            load_html(self.env, &webview, &html)?;
          }
        }
        // Enable devtools
        #[cfg(any(debug_assertions, feature = "devtools"))]
        self.env.call_static_method(
          &rust_webview_class,
          jni_str!("setWebContentsDebuggingEnabled"),
          jni_sig!("(Z)V"),
          &[devtools.into()],
        )?;
        if transparent {
          set_background_color(self.env, &webview, (0, 0, 0, 0))?;
        } else if let Some(color) = background_color {
          set_background_color(self.env, &webview, color)?;
        }
        // Create and set webview client
        let client_class_name = format!("{package}/RustWebViewClient");
        let rust_webview_client_class = find_class(self.env, activity, client_class_name.clone())?;
        let webview_client = self.env.new_object(
          &rust_webview_client_class,
          RuntimeMethodSignature::from_str(format!(
            "(L{webview_class_name};Landroid/content/Context;)V"
          ))?
          .method_signature(),
          &[(&webview).into(), activity.into()],
        )?;
        self.env.call_method(
          &webview,
          jni_str!("setWebViewClient"),
          jni_sig!("(Landroid/webkit/WebViewClient;)V"),
          &[(&webview_client).into()],
        )?;
        // Create and set webchrome client
        let rust_webchrome_client_class =
          find_class(self.env, activity, format!("{package}/RustWebChromeClient"))?;
        let web_chrome_client = self.env.new_object(
          &rust_webchrome_client_class,
          RuntimeMethodSignature::from_str(format!(
            "(L{package}/WryActivity;Ljava/lang/String;)V"
          ))?
          .method_signature(),
          &[activity.into(), (&id).into()],
        )?;
        self.env.call_method(
          &webview,
          jni_str!("setWebChromeClient"),
          jni_sig!("(Landroid/webkit/WebChromeClient;)V"),
          &[(&web_chrome_client).into()],
        )?;

        // Ipc registers itself as `window.ipc`
        let ipc_class = find_class(self.env, activity, format!("{package}/Ipc"))?;
        self.env.new_object(
          ipc_class,
          RuntimeMethodSignature::from_str(format!(
            "(L{webview_class_name};L{client_class_name};)V"
          ))?
          .method_signature(),
          &[(&webview).into(), (&webview_client).into()],
        )?;

        // Set content view
        self.env.call_method(
          activity,
          jni_str!("setContentView"),
          jni_sig!("(Landroid/view/View;)V"),
          &[(&webview).into()],
        )?;

        if let Some(on_webview_created) = on_webview_created {
          if let Err(_e) = on_webview_created(super::Context {
            env: self.env,
            activity,
            webview: &webview,
          }) {
            #[cfg(feature = "tracing")]
            tracing::warn!("failed to run webview created hook: {_e}");
          }
        }

        let webview = Arc::new(self.env.new_global_ref(webview)?);

        ACTIVITY_PROXY
          .lock()
          .unwrap()
          .get_mut(&activity_id)
          .unwrap()
          .webview
          .replace(webview);
      }
      WebViewMessage::Eval(script, callback) => {
        if let Some(webview) = get_webview(activity_id) {
          let id = EVAL_ID_GENERATOR.next() as i32;

          #[cfg(feature = "tracing")]
          let span = std::sync::Mutex::new(Some(SendEnteredSpan(
            tracing::debug_span!("wry::eval").entered(),
          )));

          EVAL_CALLBACKS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .insert(
              id,
              Box::new(move |result| {
                #[cfg(feature = "tracing")]
                span.lock().unwrap().take();

                if let Some(callback) = &callback {
                  callback(result);
                }
              }),
            );

          let s = self.env.new_string(script)?;
          self.env.call_method(
            webview.as_obj(),
            jni_str!("evalScript"),
            jni_sig!("(ILjava/lang/String;)V"),
            &[id.into(), (&s).into()],
          )?;
        }
      }
      WebViewMessage::SetBackgroundColor(background_color) => {
        if let Some(webview) = get_webview(activity_id) {
          set_background_color(self.env, webview.as_obj(), background_color)?;
        }
      }
      WebViewMessage::GetWebViewVersion(tx) => {
        if let Some(activity) = activity_proxy(activity_id).map(|p| p.activity) {
          match self
            .env
            .call_method(
              activity.as_obj(),
              jni_str!("getVersion"),
              jni_sig!("()Ljava/lang/String;"),
              &[],
            )
            .and_then(|v| jvalue_to_string(self.env, v))
          {
            Ok(version) => {
              tx.send(Ok(version)).unwrap();
            }
            Err(e) => tx.send(Err(e.into())).unwrap(),
          }
        } else {
          tx.send(Err(Error::ActivityNotFound)).unwrap();
        }
      }
      WebViewMessage::GetUrl(tx) => {
        if let Some(webview) = get_webview(activity_id) {
          let url = self
            .env
            .call_method(
              webview.as_obj(),
              jni_str!("getUrl"),
              jni_sig!("()Ljava/lang/String;"),
              &[],
            )
            .and_then(|v| jvalue_to_string(self.env, v))
            .unwrap_or_default();

          tx.send(url).unwrap()
        }
      }
      WebViewMessage::Jni(f) => {
        match activity_proxy(activity_id).map(|p| (p.activity.clone(), p.webview)) {
          Some((activity, Some(webview))) => {
            f(self.env, activity.as_obj(), webview.as_obj());
          }
          Some((activity, None)) => {
            f(self.env, activity.as_obj(), &JObject::null());
          }
          _ => {
            f(self.env, &JObject::null(), &JObject::null());
          }
        }
      }
      WebViewMessage::LoadUrl(url, headers) => {
        if let Some(webview) = get_webview(activity_id) {
          let url = self.env.new_string(url)?;
          load_url(self.env, webview.as_obj(), &url, headers, false)?;
        }
      }
      WebViewMessage::ClearAllBrowsingData => {
        if let Some(webview) = get_webview(activity_id) {
          self.env.call_method(
            webview.as_obj(),
            jni_str!("clearAllBrowsingData"),
            jni_sig!("()V"),
            &[],
          )?;
        }
      }
      WebViewMessage::LoadHtml(html) => {
        if let Some(webview) = get_webview(activity_id) {
          let html = self.env.new_string(html)?;
          load_html(self.env, webview.as_obj(), &html)?;
        }
      }
      WebViewMessage::Reload => {
        if let Some(webview) = get_webview(activity_id) {
          reload(self.env, webview.as_obj())?;
        }
      }
      WebViewMessage::GoForward => {
        if let Some(webview) = get_webview(activity_id) {
          go_forward(self.env, webview.as_obj())?;
        }
      }
      WebViewMessage::GoBack => {
        if let Some(webview) = get_webview(activity_id) {
          go_back(self.env, webview.as_obj())?;
        }
      }
      WebViewMessage::CanGoForward(tx) => {
        if let Some(webview) = get_webview(activity_id) {
          tx.send(can_go_forward(self.env, webview.as_obj())?)
            .unwrap();
        }
      }
      WebViewMessage::CanGoBack(tx) => {
        if let Some(webview) = get_webview(activity_id) {
          tx.send(can_go_back(self.env, webview.as_obj())?).unwrap();
        }
      }
      WebViewMessage::GetCookies(tx, url) => {
        if let Some(webview) = get_webview(activity_id) {
          let url = self.env.new_string(url)?;
          let cookies = self
            .env
            .call_method(
              webview.as_obj(),
              jni_str!("getCookies"),
              jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
              &[(&url).into()],
            )
            .and_then(|v| jvalue_to_string(self.env, v))
            .unwrap_or_default();

          tx.send(
            cookies
              .split("; ")
              .flat_map(|c| cookie::Cookie::parse(c.to_string()))
              .collect(),
          )
          .unwrap();
        }
      }
      WebViewMessage::OnDestroy {
        activity_id,
        webview_id,
        is_changing_configurations,
      } => {
        // keep our webview references (callbacks etc) alive if the activity is going to be recreated due to configuration changes
        // e.g. rotation, multi-window mode change, etc
        if !is_changing_configurations {
          super::destroy_webview(activity_id, &webview_id);
          remove_activity_proxy(activity_id);
        }
      }
    }
    Ok(())
  }
}

pub(super) fn jvalue_to_string(env: &mut Env, value: JValueOwned) -> JniResult<String> {
  env.cast_local::<JString>(value.l()?)?.try_to_string(env)
}

fn load_url<'a>(
  env: &mut Env<'a>,
  webview: &JObject<'a>,
  url: &JString<'a>,
  headers: Option<http::HeaderMap>,
  main_thread: bool,
) -> JniResult<()> {
  let function = if main_thread {
    jni_str!("loadUrlMainThread")
  } else {
    jni_str!("loadUrl")
  };
  if let Some(headers) = headers {
    let obj = env.new_object(jni_str!("java/util/HashMap"), jni_sig!("()V"), &[])?;
    let headers_map = {
      let headers_map = env.cast_local::<JMap>(obj)?;
      for (name, value) in headers.iter() {
        let key = env.new_string(name)?;
        let value = env.new_string(value.to_str().unwrap_or_default())?;
        headers_map.put(env, &key, &value)?;
      }
      headers_map
    };
    env.call_method(
      webview,
      function,
      jni_sig!("(Ljava/lang/String;Ljava/util/Map;)V"),
      &[url.into(), (&headers_map).into()],
    )?;
  } else {
    env.call_method(
      webview,
      function,
      jni_sig!("(Ljava/lang/String;)V"),
      &[url.into()],
    )?;
  }
  Ok(())
}

fn load_html<'a>(env: &mut Env<'a>, webview: &JObject<'a>, html: &JString<'a>) -> JniResult<()> {
  env.call_method(
    webview,
    jni_str!("loadHTMLMainThread"),
    jni_sig!("(Ljava/lang/String;)V"),
    &[html.into()],
  )?;
  Ok(())
}

fn reload<'a>(env: &mut Env<'a>, webview: &JObject<'a>) -> JniResult<()> {
  env.call_method(webview, jni_str!("reload"), jni_sig!("()V"), &[])?;
  Ok(())
}

fn go_forward<'a>(env: &mut Env<'a>, webview: &JObject<'a>) -> JniResult<()> {
  env.call_method(webview, jni_str!("goForward"), jni_sig!("()V"), &[])?;
  Ok(())
}

fn go_back<'a>(env: &mut Env<'a>, webview: &JObject<'a>) -> JniResult<()> {
  env.call_method(webview, jni_str!("goBack"), jni_sig!("()V"), &[])?;
  Ok(())
}

fn can_go_forward<'a>(env: &mut Env<'a>, webview: &JObject<'a>) -> JniResult<bool> {
  Ok(
    env
      .call_method(webview, jni_str!("canGoForward"), jni_sig!("()Z"), &[])?
      .z()?,
  )
}

fn can_go_back<'a>(env: &mut Env<'a>, webview: &JObject<'a>) -> JniResult<bool> {
  Ok(
    env
      .call_method(webview, jni_str!("canGoBack"), jni_sig!("()Z"), &[])?
      .z()?,
  )
}

fn set_background_color<'a>(
  env: &mut Env<'a>,
  webview: &JObject<'a>,
  (r, g, b, a): RGBA,
) -> JniResult<()> {
  let color = (a as i32) << 24 | (r as i32) << 16 | (g as i32) << 8 | (b as i32);
  env.call_method(
    webview,
    jni_str!("setBackgroundColor"),
    jni_sig!("(I)V"),
    &[color.into()],
  )?;
  Ok(())
}

pub(crate) enum WebViewMessage {
  CreateWebView(CreateWebViewAttributes),
  Eval(String, Option<EvalCallback>),
  SetBackgroundColor(RGBA),
  GetWebViewVersion(Sender<Result<String, Error>>),
  GetUrl(Sender<String>),
  GetCookies(Sender<Vec<cookie::Cookie<'static>>>, String),
  Jni(Box<dyn FnOnce(&mut Env, &JObject, &JObject) + Send>),
  LoadUrl(String, Option<http::HeaderMap>),
  LoadHtml(String),
  Reload,
  GoForward,
  GoBack,
  CanGoForward(Sender<bool>),
  CanGoBack(Sender<bool>),
  ClearAllBrowsingData,
  OnDestroy {
    activity_id: ActivityId,
    webview_id: WebviewId,
    is_changing_configurations: bool,
  },
}

#[derive(Clone)]
pub(crate) struct CreateWebViewAttributes {
  pub id: String,
  pub url: Option<String>,
  pub html: Option<String>,
  #[cfg(any(debug_assertions, feature = "devtools"))]
  pub devtools: bool,
  pub transparent: bool,
  pub background_color: Option<RGBA>,
  pub headers: Option<http::HeaderMap>,
  pub autoplay: bool,
  pub on_webview_created:
    Option<Arc<dyn Fn(super::Context) -> JniResult<()> + Send + Sync + 'static>>,
  pub user_agent: Option<String>,
  pub initialization_scripts: Vec<InitializationScript>,
  pub javascript_disabled: bool,
}

// SAFETY: only use this when you are sure the span will be dropped on the same thread it was entered
#[cfg(feature = "tracing")]
struct SendEnteredSpan(tracing::span::EnteredSpan);

#[cfg(feature = "tracing")]
unsafe impl Send for SendEnteredSpan {}
