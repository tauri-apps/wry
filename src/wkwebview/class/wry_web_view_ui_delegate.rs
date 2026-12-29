// Copyright 2020-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

#[cfg(target_os = "macos")]
use std::{cell::RefCell, ptr::null_mut, rc::Rc};

use block2::Block;
#[cfg(target_os = "macos")]
use objc2::ClassType;
use objc2::{
  DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::NSObject,
};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel, NSWindowDelegate};
use objc2_foundation::{MainThreadMarker, NSObjectProtocol};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSArray, NSURL};

#[cfg(target_os = "macos")]
use objc2_web_kit::WKOpenPanelParameters;
use objc2_web_kit::{
  WKFrameInfo, WKMediaCaptureType, WKPermissionDecision, WKSecurityOrigin, WKUIDelegate,
};

use crate::{NewWindowFeatures, NewWindowResponse, PermissionKind, PermissionResponse, WryWebView};

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, Default)]
struct RequestedWindowRect {
  x: Option<f64>,
  y: Option<f64>,
  width: Option<f64>,
  height: Option<f64>,
}

#[cfg(target_os = "macos")]
fn resolve_new_window_rect(
  defaults: objc2_foundation::NSRect,
  window_screen_frame: Option<objc2_foundation::NSRect>,
  fallback_screen_frame: Option<objc2_foundation::NSRect>,
  requested: RequestedWindowRect,
) -> objc2_foundation::NSRect {
  let screen_frame = window_screen_frame.or(fallback_screen_frame);
  let size = objc2_foundation::NSSize::new(
    requested.width.unwrap_or(defaults.size.width),
    requested.height.unwrap_or(defaults.size.height),
  );
  let position = objc2_foundation::NSPoint::new(
    requested.x.unwrap_or(defaults.origin.x),
    match (requested.y, screen_frame) {
      (Some(y), Some(screen_frame)) => screen_frame.size.height - y - size.height,
      _ => defaults.origin.y,
    },
  );
  objc2_foundation::NSRect::new(position, size)
}

#[cfg(target_os = "macos")]
struct NewWindow {
  #[allow(dead_code)]
  ns_window: Retained<objc2_app_kit::NSWindow>,
  #[allow(dead_code)]
  webview: Retained<objc2_web_kit::WKWebView>,
  #[allow(dead_code)]
  delegate: Retained<WryNSWindowDelegate>,
}

// SAFETY: we are not using the new window at all, just dropping it on another thread
#[cfg(target_os = "macos")]
unsafe impl Send for NewWindow {}

#[cfg(target_os = "macos")]
impl Drop for NewWindow {
  fn drop(&mut self) {
    self.webview.removeFromSuperview();
  }
}

#[cfg(target_os = "macos")]
struct WryNSWindowDelegateIvars {
  on_close: Box<dyn Fn()>,
}

#[cfg(target_os = "macos")]
define_class!(
  #[unsafe(super(NSObject))]
  #[thread_kind = MainThreadOnly]
  #[ivars = WryNSWindowDelegateIvars]
  struct WryNSWindowDelegate;

  unsafe impl NSObjectProtocol for WryNSWindowDelegate {}

  unsafe impl NSWindowDelegate for WryNSWindowDelegate {
    #[unsafe(method(windowWillClose:))]
    unsafe fn will_close(&self, _notification: &objc2_foundation::NSNotification) {
      let on_close = &self.ivars().on_close;
      on_close();
    }
  }
);

#[cfg(target_os = "macos")]
impl WryNSWindowDelegate {
  pub fn new(mtm: MainThreadMarker, on_close: Box<dyn Fn()>) -> Retained<Self> {
    let delegate = mtm
      .alloc::<WryNSWindowDelegate>()
      .set_ivars(WryNSWindowDelegateIvars { on_close });
    unsafe { msg_send![super(delegate), init] }
  }
}

pub struct WryWebViewUIDelegateIvars {
  #[cfg(target_os = "macos")]
  new_window_req_handler: Option<Box<dyn Fn(String, NewWindowFeatures) -> NewWindowResponse>>,
  #[cfg(target_os = "macos")]
  new_windows: Rc<RefCell<Vec<NewWindow>>>,
  permission_handler: Option<Box<dyn Fn(PermissionKind) -> PermissionResponse + Send + Sync>>,
}

define_class!(
  #[unsafe(super(NSObject))]
  #[thread_kind = MainThreadOnly]
  #[ivars = WryWebViewUIDelegateIvars]
  pub struct WryWebViewUIDelegate;

  unsafe impl NSObjectProtocol for WryWebViewUIDelegate {}

  unsafe impl WKUIDelegate for WryWebViewUIDelegate {
    #[cfg(target_os = "macos")]
    #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
    fn run_file_upload_panel(
      &self,
      _webview: &WryWebView,
      open_panel_params: &WKOpenPanelParameters,
      _frame: &WKFrameInfo,
      handler: &block2::Block<dyn Fn(*const NSArray<NSURL>)>,
    ) {
      unsafe {
        if MainThreadMarker::new().is_some() {
          // `+[NSOpenPanel openPanel]` returns nil when AppKit can't reach the
          // panel's XPC service, e.g. after the app bundle was replaced on
          // disk while running. Cancel the upload instead of panicking.
          let open_panel: Option<Retained<NSOpenPanel>> =
            msg_send![NSOpenPanel::class(), openPanel];
          let Some(open_panel) = open_panel else {
            (*handler).call((null_mut(),));
            return;
          };
          open_panel.setCanChooseFiles(true);
          let allow_multi = open_panel_params.allowsMultipleSelection();
          open_panel.setAllowsMultipleSelection(allow_multi);
          let allow_dir = open_panel_params.allowsDirectories();
          open_panel.setCanChooseDirectories(allow_dir);
          let ok: NSModalResponse = open_panel.runModal();
          if ok == NSModalResponseOK {
            let url = open_panel.URLs();
            (*handler).call((Retained::as_ptr(&url),));
          } else {
            (*handler).call((null_mut(),));
          }
        }
      }
    }

    // TODO: Remove in objc2 0.7.0, ref <https://github.com/madsmtm/objc2/issues/645>
    // Using not(unavailable) instead of available to prevent false positives if the build script failed to set the cfg
    #[cfg(not(macos_12_unavailable))]
    #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
    fn request_media_capture_permission(
      &self,
      _webview: &WryWebView,
      _origin: &WKSecurityOrigin,
      _frame: &WKFrameInfo,
      capture_type: WKMediaCaptureType,
      decision_handler: &Block<dyn Fn(WKPermissionDecision)>,
    ) {
      // Call user's permission handler if set
      let decision = if let Some(handler) = &self.ivars().permission_handler {
        let translate_response = |res: PermissionResponse| match res {
          PermissionResponse::Allow => WKPermissionDecision::Grant,
          PermissionResponse::Deny => WKPermissionDecision::Deny,
          PermissionResponse::Default => WKPermissionDecision::Prompt,
        };

        match capture_type {
          WKMediaCaptureType::Camera => translate_response(handler(PermissionKind::Camera)),
          WKMediaCaptureType::Microphone => translate_response(handler(PermissionKind::Microphone)),
          WKMediaCaptureType::CameraAndMicrophone => {
            let mic_res = handler(PermissionKind::Microphone);
            let cam_res = handler(PermissionKind::Camera);

            match (mic_res, cam_res) {
              (PermissionResponse::Allow, PermissionResponse::Allow) => WKPermissionDecision::Grant,
              (PermissionResponse::Deny, _) | (_, PermissionResponse::Deny) => {
                WKPermissionDecision::Deny
              }
              _ => WKPermissionDecision::Prompt,
            }
          }
          _ => translate_response(handler(PermissionKind::Other)),
        }
      } else {
        WKPermissionDecision::Grant
      };

      (*decision_handler).call((decision,));
    }

    #[cfg(target_os = "macos")]
    #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
    unsafe fn create_web_view_for_navigation_action(
      &self,
      webview: &WryWebView,
      configuration: &objc2_web_kit::WKWebViewConfiguration,
      action: &objc2_web_kit::WKNavigationAction,
      window_features: &objc2_web_kit::WKWindowFeatures,
    ) -> Option<Retained<objc2_web_kit::WKWebView>> {
      if let Some(new_window_req_handler) = &self.ivars().new_window_req_handler {
        let request = unsafe { action.request() };
        let url = request
          .URL()
          .and_then(|url| url.absoluteString())
          .map(|url| url.to_string())
          .unwrap_or_default();

        let requested = RequestedWindowRect {
          x: unsafe { window_features.x() }.map(|x| x.doubleValue()),
          y: unsafe { window_features.y() }.map(|y| y.doubleValue()),
          width: unsafe { window_features.width() }.map(|width| width.doubleValue()),
          height: unsafe { window_features.height() }.map(|height| height.doubleValue()),
        };

        match new_window_req_handler(
          url,
          NewWindowFeatures {
            size: match (requested.width, requested.height) {
              (Some(width), Some(height)) => Some(dpi::LogicalSize::new(width, height)),
              _ => None,
            },
            position: match (requested.x, requested.y) {
              (Some(x), Some(y)) => Some(dpi::LogicalPosition::new(x, y)),
              _ => None,
            },
            opener: crate::NewWindowOpener {
              webview: webview.into(),
              target_configuration: configuration.into(),
            },
          },
        ) {
          NewWindowResponse::Allow => {
            let mtm = self.mtm();

            let current_window = webview.window();
            let defaults = current_window
              .as_ref()
              .map_or_else(|| webview.frame(), |window| window.frame());
            let window_screen_frame = current_window
              .as_ref()
              .and_then(|window| window.screen())
              .map(|screen| screen.frame());
            let fallback_screen_frame = if window_screen_frame.is_some() {
              None
            } else {
              objc2_app_kit::NSScreen::mainScreen(mtm)
                .or_else(|| objc2_app_kit::NSScreen::screens(mtm).firstObject())
                .map(|screen| screen.frame())
            };
            let rect = resolve_new_window_rect(
              defaults,
              window_screen_frame,
              fallback_screen_frame,
              requested,
            );

            let mut flags = objc2_app_kit::NSWindowStyleMask::Titled
              | objc2_app_kit::NSWindowStyleMask::Closable
              | objc2_app_kit::NSWindowStyleMask::Miniaturizable;
            let resizable = unsafe { window_features.allowsResizing() }
              .is_none_or(|resizable| resizable.boolValue());
            if resizable {
              flags |= objc2_app_kit::NSWindowStyleMask::Resizable;
            }

            let window = unsafe {
              objc2_app_kit::NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<objc2_app_kit::NSWindow>(),
                rect,
                flags,
                objc2_app_kit::NSBackingStoreType::Buffered,
                false,
              )
            };

            // SAFETY: Disable auto-release when closing windows.
            // This is required when creating `NSWindow` outside a window
            // controller.
            unsafe { window.setReleasedWhenClosed(false) };

            let webview = unsafe {
              objc2_web_kit::WKWebView::initWithFrame_configuration(
                mtm.alloc::<objc2_web_kit::WKWebView>(),
                window.frame(),
                configuration,
              )
            };

            let new_windows = self.ivars().new_windows.clone();
            let window_id = Retained::as_ptr(&window) as usize;
            let delegate = WryNSWindowDelegate::new(
              mtm,
              Box::new(move || {
                new_windows
                  .borrow_mut()
                  .retain(|window| Retained::as_ptr(&window.ns_window) as usize != window_id);
              }),
            );
            window.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*delegate)));

            window.setContentView(Some(&webview));
            window.makeKeyAndOrderFront(None);

            self.ivars().new_windows.borrow_mut().push(NewWindow {
              ns_window: window,
              webview: webview.clone(),
              delegate,
            });

            Some(webview)
          }
          NewWindowResponse::Create { webview } => Some(webview),
          NewWindowResponse::Deny => None,
        }
      } else {
        None
      }
    }
  }
);

impl WryWebViewUIDelegate {
  pub fn new(
    mtm: MainThreadMarker,
    new_window_req_handler: Option<Box<dyn Fn(String, NewWindowFeatures) -> NewWindowResponse>>,
    permission_handler: Option<Box<dyn Fn(PermissionKind) -> PermissionResponse + Send + Sync>>,
  ) -> Retained<Self> {
    #[cfg(target_os = "ios")]
    let _new_window_req_handler = new_window_req_handler;

    let delegate = mtm
      .alloc::<WryWebViewUIDelegate>()
      .set_ivars(WryWebViewUIDelegateIvars {
        #[cfg(target_os = "macos")]
        new_window_req_handler,
        #[cfg(target_os = "macos")]
        new_windows: Rc::new(RefCell::new(vec![])),
        permission_handler,
      });
    unsafe { msg_send![super(delegate), init] }
  }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
  use super::*;
  use objc2_foundation::{NSPoint, NSRect, NSSize};

  fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
  }

  #[test]
  fn new_window_rect_uses_window_screen_when_present() {
    let defaults = rect(10.0, 20.0, 800.0, 600.0);
    let window_screen = rect(0.0, 0.0, 1440.0, 900.0);
    let fallback_screen = rect(0.0, 0.0, 1920.0, 1080.0);
    let requested = RequestedWindowRect {
      x: Some(100.0),
      y: Some(50.0),
      width: Some(400.0),
      height: Some(300.0),
    };

    let result = resolve_new_window_rect(
      defaults,
      Some(window_screen),
      Some(fallback_screen),
      requested,
    );

    assert_eq!(result, rect(100.0, 550.0, 400.0, 300.0));
  }

  #[test]
  fn new_window_rect_uses_defaults_when_nothing_requested() {
    let defaults = rect(10.0, 20.0, 800.0, 600.0);
    let window_screen = rect(0.0, 0.0, 1440.0, 900.0);

    let result = resolve_new_window_rect(
      defaults,
      Some(window_screen),
      None,
      RequestedWindowRect::default(),
    );

    assert_eq!(result, defaults);
  }

  #[test]
  fn new_window_rect_handles_partial_requested_features() {
    let defaults = rect(10.0, 20.0, 800.0, 600.0);
    let window_screen = rect(0.0, 0.0, 1440.0, 900.0);

    let x_and_width = resolve_new_window_rect(
      defaults,
      Some(window_screen),
      None,
      RequestedWindowRect {
        x: Some(120.0),
        y: None,
        width: Some(500.0),
        height: None,
      },
    );
    assert_eq!(x_and_width, rect(120.0, 20.0, 500.0, 600.0));

    let y_and_height = resolve_new_window_rect(
      defaults,
      Some(window_screen),
      None,
      RequestedWindowRect {
        x: None,
        y: Some(100.0),
        width: None,
        height: Some(250.0),
      },
    );
    assert_eq!(y_and_height, rect(10.0, 550.0, 800.0, 250.0));
  }

  #[test]
  fn new_window_rect_falls_back_to_fallback_screen_when_window_has_no_screen() {
    let defaults = rect(-30000.0, -30000.0, 800.0, 600.0);
    let fallback_screen = rect(0.0, 0.0, 1920.0, 1080.0);
    let requested = RequestedWindowRect {
      x: Some(100.0),
      y: Some(80.0),
      width: Some(400.0),
      height: Some(300.0),
    };

    let result = resolve_new_window_rect(defaults, None, Some(fallback_screen), requested);

    assert_eq!(result, rect(100.0, 700.0, 400.0, 300.0));
  }

  #[test]
  fn new_window_rect_handles_no_screen_without_panicking() {
    let defaults = rect(-30000.0, -30000.0, 800.0, 600.0);

    let with_requested = resolve_new_window_rect(
      defaults,
      None,
      None,
      RequestedWindowRect {
        x: Some(100.0),
        y: Some(80.0),
        width: Some(400.0),
        height: Some(300.0),
      },
    );
    assert_eq!(with_requested, rect(100.0, -30000.0, 400.0, 300.0));

    let without_requested =
      resolve_new_window_rect(defaults, None, None, RequestedWindowRect::default());
    assert_eq!(without_requested, defaults);
  }
}
