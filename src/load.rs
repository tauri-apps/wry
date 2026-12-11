/// A main-frame load that ended without a response from the server.
///
/// See [`crate::WebViewBuilder::with_load_failed_handler`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoadFailure {
  /// The URL that failed to load, empty when the platform does not report it.
  pub url: String,
  /// Why the load failed.
  pub error: LoadError,
}

/// The reason a load failed.
///
/// See [`crate::WebViewBuilder::with_load_failed_handler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoadError {
  /// The device is not connected to a network.
  ///
  /// ## Platform-specific
  ///
  /// - **Android**: Never produced; the platform reports an offline device as
  ///   [`LoadError::HostNotFound`] or [`LoadError::ConnectionFailed`].
  Offline,
  /// The host name could not be resolved.
  HostNotFound,
  /// The connection to the server could not be established or was lost.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows**: A refused connection is reported as [`LoadError::Other`], and an aborted
  ///   connection is not reported.
  ConnectionFailed,
  /// The server did not respond in time.
  Timeout,
  /// The TLS handshake failed or the server certificate was rejected.
  ///
  /// ## Platform-specific
  ///
  /// - **Android**: Certificate errors (`WebViewClient.onReceivedSslError`) are not reported.
  Tls,
  /// Any other failure.
  Other,
}
