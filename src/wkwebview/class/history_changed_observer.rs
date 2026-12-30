// Copyright 2020-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{ffi::c_void, ptr::null_mut};

use objc2::{
  AllocAnyThread, DefinedClass, define_class, msg_send,
  rc::Retained,
  runtime::{AnyObject, NSObject},
};
use objc2_foundation::{
  NSDictionary, NSKeyValueChangeKey, NSKeyValueObservingOptions,
  NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSString, ns_string,
};

use crate::{HistoryState, WryWebView};

pub struct HistoryChangedObserverIvars {
  pub object: Retained<WryWebView>,
  pub handler: Box<dyn Fn(HistoryState)>,
}

define_class!(
  #[unsafe(super(NSObject))]
  #[ivars = HistoryChangedObserverIvars]
  pub struct HistoryChangedObserver;

  /// NSKeyValueObserving.
  impl HistoryChangedObserver {
    #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
    fn observe_value_for_key_path(
      &self,
      _key_path: Option<&NSString>,
      _of_object: Option<&AnyObject>,
      _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
      _context: *mut c_void,
    ) {
      let ivars = self.ivars();
      let state = unsafe {
        HistoryState {
          can_go_back: ivars.object.canGoBack(),
          can_go_forward: ivars.object.canGoForward(),
        }
      };
      (ivars.handler)(state);
    }
  }

  unsafe impl NSObjectProtocol for HistoryChangedObserver {}
);

impl HistoryChangedObserver {
  pub fn new(webview: Retained<WryWebView>, handler: Box<dyn Fn(HistoryState)>) -> Retained<Self> {
    let observer = Self::alloc().set_ivars(HistoryChangedObserverIvars {
      object: webview,
      handler,
    });

    let observer: Retained<Self> = unsafe { msg_send![super(observer), init] };

    for key_path in [ns_string!("canGoBack"), ns_string!("canGoForward")] {
      unsafe {
        observer
          .ivars()
          .object
          .addObserver_forKeyPath_options_context(
            &observer,
            key_path,
            NSKeyValueObservingOptions::New,
            null_mut(),
          );
      }
    }

    observer
  }
}

impl Drop for HistoryChangedObserver {
  fn drop(&mut self) {
    for key_path in [ns_string!("canGoBack"), ns_string!("canGoForward")] {
      unsafe {
        self
          .ivars()
          .object
          .removeObserver_forKeyPath(self, key_path);
      }
    }
  }
}
