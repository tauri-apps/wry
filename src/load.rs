/// The reason a load failed.
///
/// See [`crate::PageLoadEvent::Failed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoadError {
  /// The device is not connected to a network.
  ///
  /// ## Platform-specific
  ///
  /// - **Android**: Never produced; an offline device is reported as [`LoadError::HostNotFound`].
  /// - **Linux**: An offline device may be reported as [`LoadError::HostNotFound`].
  Offline,
  /// The host name could not be resolved.
  HostNotFound,
  /// The connection to the server could not be established or was lost.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows**: WebView2 has no specific status for a refused connection, so it is reported as
  ///   [`LoadError::Other`]. An aborted connection is not reported.
  ConnectionFailed,
  /// The server did not respond in time.
  Timeout,
  /// The TLS handshake failed or the server certificate was rejected.
  ///
  /// ## Platform-specific
  ///
  /// - **Android**: Not produced for a rejected certificate; the load is reported as
  ///   [`crate::PageLoadEvent::Finished`].
  Tls,
  /// Any other failure.
  Other,
}
