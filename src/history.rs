/// Whether the webview can go back or forward.
///
/// See [`crate::WebViewBuilder::with_history_changed_handler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct HistoryState {
  /// Whether there is an entry to go back to.
  pub can_go_back: bool,
  /// Whether there is an entry to go forward to.
  pub can_go_forward: bool,
}
