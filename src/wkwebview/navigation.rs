use objc2::DeclaredClass;
use objc2_foundation::{NSHTTPURLResponse, NSObjectProtocol, NSString, NSURLResponse, ns_string};
use objc2_web_kit::{
  WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationResponse,
  WKNavigationResponsePolicy,
};

#[cfg(target_os = "ios")]
use crate::wkwebview::ios::WKWebView::WKWebView;
#[cfg(target_os = "macos")]
use objc2_web_kit::WKWebView;

use crate::PageLoadEvent;

use super::class::wry_navigation_delegate::WryNavigationDelegate;

pub(crate) fn did_commit_navigation(
  this: &WryNavigationDelegate,
  webview: &WKWebView,
  _navigation: &WKNavigation,
) {
  unsafe {
    // Call on_load_handler
    if let Some(on_page_load) = &this.ivars().on_page_load_handler {
      on_page_load(PageLoadEvent::Started);
    }

    // Inject scripts
    let mut pending_scripts = this.ivars().pending_scripts.lock().unwrap();
    if let Some(scripts) = &*pending_scripts {
      for script in scripts {
        #[cfg(feature = "tracing")]
        let handler = block2::RcBlock::new(
          |_val: *mut objc2::runtime::AnyObject, err: *mut objc2_foundation::NSError| {
            if !err.is_null() {
              let description = (*err).localizedDescription().to_string();
              tracing::debug!("Exception during script eval: {description}");
            }
          },
        );
        #[cfg(feature = "tracing")]
        let handler = Some(&*handler);
        #[cfg(not(feature = "tracing"))]
        let handler = None;

        webview.evaluateJavaScript_completionHandler(&NSString::from_str(script), handler);
      }
      *pending_scripts = None;
    }
  }
}

pub(crate) fn did_finish_navigation(
  this: &WryNavigationDelegate,
  _webview: &WKWebView,
  _navigation: &WKNavigation,
) {
  if let Some(on_page_load) = &this.ivars().on_page_load_handler {
    on_page_load(PageLoadEvent::Finished);
  }
}

// Navigation handler
pub(crate) fn navigation_policy(
  this: &WryNavigationDelegate,
  _webview: &WKWebView,
  action: &WKNavigationAction,
  handler: &block2::Block<dyn Fn(WKNavigationActionPolicy)>,
) {
  unsafe {
    // <https://developer.apple.com/documentation/webkit/wknavigationaction/shouldperformdownload>
    // Available: macOS 11.3+, iOS 14.5+
    let can_download = action.respondsToSelector(objc2::sel!(shouldPerformDownload));
    let should_download: bool = if can_download {
      action.shouldPerformDownload()
    } else {
      false
    };
    let request = action.request();
    // The request URL is nullable: a navigation with no URL cannot be
    // evaluated against the navigation policy, so cancel it.
    let Some(url) = request.URL().and_then(|url| url.absoluteString()) else {
      (*handler).call((WKNavigationActionPolicy::Cancel,));
      return;
    };

    let ivars = this.ivars();
    let policy = action_policy(
      should_download,
      ivars.has_download_handler,
      action.targetFrame().is_none() && ivars.has_new_window_handler,
      || (ivars.navigation_policy_function)(url.to_string()),
    );
    (*handler).call((policy,));
  }
}

/// An action that opens a new window has no target frame. WebKit sends it here first, then to
/// `webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:`. With a new window
/// handler set, that handler decides, so the navigation handler does not get the action.
fn action_policy(
  should_download: bool,
  has_download_handler: bool,
  opens_new_window: bool,
  allows_navigation: impl FnOnce() -> bool,
) -> WKNavigationActionPolicy {
  if should_download {
    if has_download_handler {
      WKNavigationActionPolicy::Download
    } else {
      WKNavigationActionPolicy::Cancel
    }
  } else if opens_new_window || allows_navigation() {
    WKNavigationActionPolicy::Allow
  } else {
    WKNavigationActionPolicy::Cancel
  }
}

// Navigation handler
pub(crate) fn navigation_policy_response(
  this: &WryNavigationDelegate,
  _webview: &WKWebView,
  response: &WKNavigationResponse,
  handler: &block2::Block<dyn Fn(WKNavigationResponsePolicy)>,
) {
  unsafe {
    let can_show_mime_type = response.canShowMIMEType();

    // WebKit leaves `Content-Disposition: attachment` to the client and commits a
    // displayable attachment (PDF, image, text...) as a page otherwise, which shows
    // up blank. Download it instead, as browsers and the other backends do.
    if !can_show_mime_type || is_attachment(&response.response()) {
      let has_download_handler = this.ivars().has_download_handler;
      if has_download_handler {
        (*handler).call((WKNavigationResponsePolicy::Download,));
        return;
      }
    }

    (*handler).call((WKNavigationResponsePolicy::Allow,));
  }
}

/// Whether the response is an HTTP response with `Content-Disposition: attachment`.
fn is_attachment(response: &NSURLResponse) -> bool {
  let Some(response) = response.downcast_ref::<NSHTTPURLResponse>() else {
    return false;
  };
  // `valueForHTTPHeaderField:` needs macOS 10.15 / iOS 13, so search `allHeaderFields` manually.
  // The URL loading system should normalize the header name but the NSDictionary look-up is also
  // case-insensitive in obj-c so this matches content-type and Content-Type alike anyway.
  let headers = response.allHeaderFields();
  headers
    .valueForKey(ns_string!("Content-Disposition"))
    .and_then(|value| value.downcast::<NSString>().ok())
    .is_some_and(|disposition| {
      disposition
        .to_string()
        .split(';')
        .next()
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("attachment"))
    })
}

pub(crate) fn web_content_process_did_terminate(
  this: &WryNavigationDelegate,
  _webview: &WKWebView,
) {
  if let Some(on_web_content_process_terminate) =
    &this.ivars().on_web_content_process_terminate_handler
  {
    on_web_content_process_terminate();
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::cell::Cell;

  /// The policy, and whether the navigation handler got the action.
  fn decide(
    should_download: bool,
    opens_new_window: bool,
    allows: bool,
  ) -> (WKNavigationActionPolicy, bool) {
    let asked = Cell::new(false);
    let policy = action_policy(should_download, true, opens_new_window, || {
      asked.set(true);
      allows
    });
    (policy, asked.get())
  }

  #[test]
  fn new_window_action_skips_navigation_handler() {
    assert_eq!(
      decide(false, true, false),
      (WKNavigationActionPolicy::Allow, false)
    );
  }

  #[test]
  fn navigation_handler_decides_navigation() {
    assert_eq!(
      decide(false, false, true),
      (WKNavigationActionPolicy::Allow, true)
    );
    assert_eq!(
      decide(false, false, false),
      (WKNavigationActionPolicy::Cancel, true)
    );
  }

  #[test]
  fn download_skips_navigation_handler() {
    assert_eq!(
      decide(true, true, false),
      (WKNavigationActionPolicy::Download, false)
    );
    assert_eq!(
      action_policy(true, false, false, || true),
      WKNavigationActionPolicy::Cancel
    );
  }
}
