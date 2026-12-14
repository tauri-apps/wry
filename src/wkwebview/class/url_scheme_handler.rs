// Copyright 2020-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{
  borrow::Cow,
  cell::RefCell,
  collections::BTreeSet,
  ffi::{CStr, CString, c_char},
  ptr::{self, NonNull},
};

use dispatch2::{DispatchQueue, MainThreadBound};
use http::{Request, Response as HttpResponse, StatusCode, header::CONTENT_LENGTH};
use objc2::{
  AllocAnyThread, ClassType, MainThreadMarker, MainThreadOnly, Message,
  rc::Retained,
  runtime::{AnyClass, AnyObject, ClassBuilder, ProtocolObject},
};
use objc2_foundation::{
  NSData, NSError, NSHTTPURLResponse, NSMutableDictionary, NSObject, NSString, NSURL,
  NSURLErrorBadServerResponse, NSURLErrorDomain,
};
use objc2_web_kit::{WKURLSchemeHandler, WKURLSchemeTask};

use crate::{RequestAsyncResponder, WryWebView, wkwebview::WEBVIEW_STATE};
use task::Task;

pub fn create(name: &str) -> &AnyClass {
  unsafe {
    // Include the address of WEBVIEW_STATE in the class name so that each dylib in the process
    // gets its own ObjC class with method pointers into its own code and data segments.
    let unique_id = std::ptr::addr_of!(WEBVIEW_STATE) as usize;
    let scheme_name = format!("{name}URLSchemeHandler_{unique_id:x}\0");
    let scheme_name = CStr::from_bytes_with_nul(scheme_name.as_bytes()).unwrap();
    let cls = ClassBuilder::new(scheme_name, NSObject::class());
    match cls {
      Some(mut cls) => {
        cls.add_ivar::<*mut c_char>(c"webview_id");
        cls.add_ivar::<usize>(c"protocol_index");
        cls.add_method(
          objc2::sel!(webView:startURLSchemeTask:),
          start_task as extern "C" fn(_, _, _, _),
        );
        cls.add_method(
          objc2::sel!(webView:stopURLSchemeTask:),
          stop_task as extern "C" fn(_, _, _, _),
        );
        cls.add_method(objc2::sel!(dealloc), dealloc as extern "C" fn(_, _));
        cls.register()
      }
      None => AnyClass::get(scheme_name).expect("Failed to get the class definition"),
    }
  }
}

// Task handler for custom protocol
extern "C" fn start_task(
  this: &AnyObject,
  _sel: objc2::runtime::Sel,
  webview: &WryWebView,
  task: &ProtocolObject<dyn WKURLSchemeTask>,
) {
  #[cfg(feature = "tracing")]
  let span =
    tracing::info_span!(parent: None, "wry::custom_protocol::handle", uri = tracing::field::Empty)
      .entered();

  let ivar = this.class().instance_variable(c"webview_id").unwrap();
  // Owned copy: the handler frees the ivar's string on dealloc, and the responder below may
  // outlive this call.
  let webview_id = unsafe {
    let webview_id_ptr: *mut c_char = *ivar.load(this);
    CStr::from_ptr(webview_id_ptr)
      .to_str()
      .ok()
      .unwrap_or_default()
      .to_owned()
  };

  let ivar = this.class().instance_variable(c"protocol_index").unwrap();
  let protocol_index: usize = unsafe { *ivar.load(this) };

  let function = WEBVIEW_STATE
    .read()
    .unwrap()
    .get(&webview_id)
    .and_then(|v| v.protocol_ptrs.get(protocol_index))
    .cloned();

  if let Some(function) = function {
    // Get url request
    let request = unsafe { task.request() };
    let url = request.URL().unwrap();

    let uri = url.absoluteString().unwrap().to_string();

    #[cfg(feature = "tracing")]
    span.record("uri", uri.clone());

    // Get request method (GET, POST, PUT etc...)
    let method = request.HTTPMethod().unwrap().to_string();

    // Prepare our HttpRequest
    let mut http_request = Request::builder().uri(uri).method(method.as_str());

    // Get body
    let mut sent_form_body = Vec::new();
    let mut body_stream_failed = false;
    let body = request.HTTPBody();
    let body_stream = request.HTTPBodyStream();
    if let Some(body) = body {
      sent_form_body = body.to_vec();
    } else if let Some(body_stream) = body_stream {
      body_stream.open();

      // Read until the stream reports its end (0) or an error (-1). `hasBytesAvailable` being
      // false only means nothing is buffered right now, not that the body ended, and small reads
      // make large bodies slow on the main thread.
      const BODY_STREAM_CHUNK: usize = 1 << 20;
      let mut buf = vec![0u8; BODY_STREAM_CHUNK];
      loop {
        let count =
          unsafe { body_stream.read_maxLength(NonNull::new(buf.as_mut_ptr()).unwrap(), buf.len()) };
        if count <= 0 {
          body_stream_failed = count < 0;
          break;
        }
        sent_form_body.extend_from_slice(&buf[..count as usize]);
      }

      body_stream.close();
    }

    // Extract all headers fields
    let all_headers = request.allHTTPHeaderFields();

    // get all our headers values and inject them in our request
    if let Some(all_headers) = all_headers {
      for current_header in all_headers.allKeys().iter() {
        let header_value = all_headers.valueForKey(&current_header).unwrap();
        // inject the header into the request
        http_request = http_request.header(current_header.to_string(), header_value.to_string());
      }
    }

    let task = Task::start(webview.mtm(), task);

    // Don't hand the handler a truncated body as if it were whole.
    if body_stream_failed {
      #[cfg(feature = "tracing")]
      tracing::error!(
        ?url,
        "Couldn't read the custom protocol request body, failing the request"
      );
      task.error(webview.mtm());
      return;
    }

    let responder: Box<dyn FnOnce(HttpResponse<Cow<'static, [u8]>>) + Send> =
      Box::new(move |sent_response| {
        #[cfg(feature = "tracing")]
        let span = tracing::info_span!("wry::custom_protocol::call_handler"); // create before moving threads
        on_main(move |mtm| {
          #[cfg(feature = "tracing")]
          let _span = span.entered();

          match webkit_response(&url, sent_response) {
            Some((response, body)) => task.respond(mtm, &response, &body),
            None => {
              #[cfg(feature = "tracing")]
              tracing::error!(
                ?url,
                "Couldn't convert the custom protocol response for WebKit, failing the request"
              );
              task.error(mtm)
            }
          }
        })
      });

    // send response
    match http_request.body(sent_form_body) {
      Ok(final_request) => {
        #[cfg(feature = "tracing")]
        let _span = tracing::info_span!("wry::custom_protocol::call_handler").entered();

        function(
          &webview_id,
          final_request,
          RequestAsyncResponder { responder },
        );
      }
      Err(_) => {
        let mut not_found = HttpResponse::default();
        *not_found.status_mut() = StatusCode::NOT_FOUND;
        responder(not_found);
      }
    };
  } else {
    #[cfg(feature = "tracing")]
    tracing::warn!(
      "Either WebView or WebContext instance is dropped! This handler shouldn't be called."
    );
  };
}

/// Sends custom protocol responses to WebKit, unless WebKit already stopped the request.
///
/// WebKit hands us each request as a task. It stops the task on the main thread when it no longer
/// wants the response (e.g. a page reload), and calling a stopped task throws an exception.
/// Responding on the main thread keeps WebKit from stopping a task mid-response.
mod task {
  use std::mem::ManuallyDrop;

  use super::*;

  type WKTask = ProtocolObject<dyn WKURLSchemeTask>;

  /// Memory addresses of the tasks we can still respond to.
  struct Live(RefCell<BTreeSet<usize>>);

  impl Live {
    fn addresses(mtm: MainThreadMarker) -> &'static Self {
      static LIVE: MainThreadBound<Live> = MainThreadBound::new(
        Live(RefCell::new(BTreeSet::new())),
        // SAFETY: a static's initializer runs at compile time, on no thread.
        unsafe { MainThreadMarker::new_unchecked() },
      );

      LIVE.get(mtm)
    }

    /// Returns `false` if the task already existed.
    fn insert(&self, task: &WKTask) -> bool {
      let inserted = self.0.borrow_mut().insert(ptr::from_ref(task).addr());
      debug_assert!(inserted, "WebKit started a task that is already live");
      inserted
    }

    /// Returns `true` if the task was live.
    fn remove(&self, task: &WKTask) -> bool {
      self.0.borrow_mut().remove(&ptr::from_ref(task).addr())
    }
  }

  /// A responder's task.
  ///
  /// [`Retained`] prevents the task's deallocation, so the allocator can't reuse its address.
  /// Responding or dropping consumes the `Task`, releasing the task on the main thread. `Task` is
  /// [`Send`], but its methods take a [`MainThreadMarker`] to force main thread execution.
  pub(super) struct Task(ManuallyDrop<MainThreadBound<Retained<WKTask>>>);

  impl Task {
    pub(super) fn start(mtm: MainThreadMarker, task: &WKTask) -> Self {
      Live::addresses(mtm).insert(task);
      Self(ManuallyDrop::new(MainThreadBound::new(task.retain(), mtm)))
    }

    pub(super) fn stop(mtm: MainThreadMarker, task: &WKTask) {
      Live::addresses(mtm).remove(task);
    }

    pub(super) fn respond(
      self,
      mtm: MainThreadMarker,
      response: &NSHTTPURLResponse,
      body: &NSData,
    ) {
      let Some(task) = self.take(mtm) else { return };

      // SAFETY: Called in WebKit's documented order. See `Self::take`.
      unsafe {
        task.didReceiveResponse(response);
        task.didReceiveData(body);
        task.didFinish();
      }
    }

    pub(super) fn error(self, mtm: MainThreadMarker) {
      let Some(task) = self.take(mtm) else { return };

      // SAFETY: No other webkit calls have been called for the task yet. See `Self::take`.
      unsafe {
        task.didFailWithError(&NSError::new(NSURLErrorBadServerResponse, NSURLErrorDomain))
      };
    }

    /// Takes out the tracked task, returning `None` if WebKit stopped it.
    ///
    /// Don't hold onto the returned task or its address. Calling the task after a response throws.
    /// Once the [`Retained`] drops, the allocator can reuse the address.
    fn take(self, mtm: MainThreadMarker) -> Option<Retained<WKTask>> {
      let task = self.0.get(mtm);
      Live::addresses(mtm).remove(task).then(|| task.retain())
    }
  }

  impl Drop for Task {
    fn drop(&mut self) {
      // SAFETY: The `ManuallyDrop` is never used again.
      let task = unsafe { ManuallyDrop::take(&mut self.0) };

      // `drop` can run on any thread. Remove the address and drop the `Retained` together on main,
      // where nothing can run between them.
      on_main(move |mtm| {
        let task: Retained<_> = task.into_inner(mtm);
        Live::addresses(mtm).remove(&task);
      });
    }
  }
}

/// Converts `sent_response` for WebKit, or `None` if Foundation rejects it.
fn webkit_response(
  url: &NSURL,
  sent_response: HttpResponse<Cow<'_, [u8]>>,
) -> Option<(Retained<NSHTTPURLResponse>, Retained<NSData>)> {
  let content_len = sent_response.body().len();
  let wanted_version = format!("{:#?}", sent_response.version());

  let headers = NSMutableDictionary::new();
  headers.insert(
    &*NSString::from_str(CONTENT_LENGTH.as_str()),
    &*NSString::from_str(&content_len.to_string()),
  );

  for (name, value) in sent_response.headers().iter() {
    if let Ok(value) = value.to_str() {
      headers.insert(
        &*NSString::from_str(name.as_str()),
        &*NSString::from_str(value),
      );
    }
  }

  let urlresponse = NSHTTPURLResponse::alloc();
  let response = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
    urlresponse,
    url,
    sent_response.status().as_u16() as isize,
    Some(&NSString::from_str(&wanted_version)),
    Some(&headers),
  )?;

  let data = match sent_response.into_body() {
    Cow::Owned(content) => NSData::from_vec(content),
    Cow::Borrowed(content) => NSData::with_bytes(content),
  };

  Some((response, data))
}

/// Runs `f` on the main thread, queuing it when called from another thread.
fn on_main(f: impl FnOnce(MainThreadMarker) + Send + 'static) {
  match MainThreadMarker::new() {
    Some(mtm) => f(mtm),
    None => DispatchQueue::main().exec_async(move || {
      // SAFETY: the main queue runs on the main thread.
      f(unsafe { MainThreadMarker::new_unchecked() })
    }),
  }
}

extern "C" fn stop_task(
  _this: &ProtocolObject<dyn WKURLSchemeHandler>,
  _sel: objc2::runtime::Sel,
  webview: &WryWebView,
  task: &ProtocolObject<dyn WKURLSchemeTask>,
) {
  Task::stop(webview.mtm(), task);
}

extern "C" fn dealloc(this: &AnyObject, _sel: objc2::runtime::Sel) {
  unsafe {
    // Zero-initialized by `new`, so it may be null before `new_ns_view` sets it.
    let ivar = this.class().instance_variable(c"webview_id").unwrap();
    let webview_id: *mut c_char = *ivar.load(this);
    if !webview_id.is_null() {
      drop(CString::from_raw(webview_id));
    }

    let _: () = objc2::msg_send![super(this, NSObject::class()), dealloc];
  }
}
