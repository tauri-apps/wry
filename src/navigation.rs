/// A navigation the webview is about to perform.
///
/// See [`crate::WebViewBuilder::with_navigation_request_handler`].
///
/// ## Platform-specific
///
/// - **Android**: For a navigation started by the app, such as [`crate::WebView::load_url`] or the
///   client's own reload of a redirected custom protocol URL, `user_initiated`, `redirect` and
///   `main_frame` are `None`.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationRequest {
  /// The URL being navigated to.
  pub url: String,
  /// What started the navigation.
  pub kind: NavigationKind,
  /// Whether the navigation was started by a user gesture.
  ///
  /// ## Platform-specific
  ///
  /// - **macOS / iOS**: Always `None`; WebKit has no public API for it.
  /// - **Windows**: Also `Some(true)` for navigations started by the app, such as
  ///   [`crate::WebView::load_url`].
  pub user_initiated: Option<bool>,
  /// Whether the navigation is the result of an HTTP redirect.
  ///
  /// ## Platform-specific
  ///
  /// - **macOS / iOS**: Always `None`; WebKit has no public API for it. A redirect keeps the
  ///   [`NavigationRequest::kind`] of the navigation it redirects.
  pub redirect: Option<bool>,
  /// Whether the navigation targets the main frame.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows**: Always `Some(true)`; only main frame navigations reach the handler.
  /// - **macOS / iOS**: `None` for a navigation that targets a new window.
  /// - **Linux**: Always `None`. Iframe navigations also reach the handler, so they cannot be
  ///   told from main frame ones.
  pub main_frame: Option<bool>,
}

/// What started a navigation.
///
/// See [`NavigationRequest::kind`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavigationKind {
  /// A link was activated.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows / Android**: Reported as [`NavigationKind::Other`].
  Link,
  /// A form was submitted.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows**: Reported as [`NavigationKind::Other`].
  /// - **Android**: POST submissions do not reach the handler; others are reported as
  ///   [`NavigationKind::Other`].
  FormSubmit,
  /// A form was submitted again, for example by reloading or going back to a page that was
  /// the result of a form submission.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows**: Not told apart: reported as [`NavigationKind::Reload`] or
  ///   [`NavigationKind::BackForward`], or as [`NavigationKind::Other`] on WebView2 Runtime versions
  ///   without `ICoreWebView2NavigationStartingEventArgs3`.
  /// - **Android**: Does not reach the handler.
  FormResubmit,
  /// The back/forward list was traversed.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows**: Reported as [`NavigationKind::Other`] on WebView2 Runtime versions without
  ///   `ICoreWebView2NavigationStartingEventArgs3`.
  /// - **Android**: Does not reach the handler.
  BackForward,
  /// The page was reloaded.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows**: Reported as [`NavigationKind::Other`] on WebView2 Runtime versions without
  ///   `ICoreWebView2NavigationStartingEventArgs3`.
  /// - **Android**: Does not reach the handler.
  Reload,
  /// Any other navigation, or one the platform does not classify.
  Other,
}
