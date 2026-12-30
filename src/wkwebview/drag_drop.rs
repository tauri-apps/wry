// Copyright 2020-2023 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{ffi::CStr, path::PathBuf};

use objc2::{
  ClassType, DeclaredClass,
  runtime::{Bool, ProtocolObject},
};
#[allow(deprecated)]
use objc2_app_kit::NSFilenamesPboardType;
use objc2_app_kit::{NSDragOperation, NSDraggingInfo};
use objc2_foundation::{NSArray, NSObjectProtocol, NSPoint, NSString, NSURL};

use crate::DragDropEvent;

use super::WryWebView;

pub(crate) unsafe fn collect_paths(drag_info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
  unsafe {
    let pb = drag_info.draggingPasteboard();
    let mut drag_drop_paths = Vec::new();

    // `readObjectsForClasses:options:` covers both sources publishing per-item
    // `public.file-url` types and the legacy `NSFilenamesPboardType` payload,
    // which `propertyListForType:` can fail to materialize even when
    // `availableTypeFromArray:` advertises it.
    let url_classes = NSArray::from_slice(&[NSURL::class()]);
    if let Some(items) = pb.readObjectsForClasses_options(&url_classes, None) {
      for item in items.iter() {
        if let Some(url) = item.downcast_ref::<NSURL>() {
          if !url.isFileURL() {
            continue;
          }
          // `filePathURL` resolves file reference URLs (`file:///.file/id=...`)
          // to file path URLs, and returns `None` when resolution fails.
          if let Some(path) = url.filePathURL().and_then(|url| url.path()) {
            let path = CStr::from_ptr(path.UTF8String()).to_string_lossy();
            drag_drop_paths.push(PathBuf::from(path.into_owned()));
          }
        }
      }
      if !drag_drop_paths.is_empty() {
        return drag_drop_paths;
      }
    }

    #[allow(deprecated)]
    {
      let types = NSArray::arrayWithObject(NSFilenamesPboardType);
      if pb.availableTypeFromArray(&types).is_some() {
        if let Some(paths) = pb.propertyListForType(NSFilenamesPboardType) {
          if let Ok(paths) = paths.downcast::<NSArray>() {
            for path in paths {
              if let Ok(path) = path.downcast::<NSString>() {
                let path = CStr::from_ptr(path.UTF8String()).to_string_lossy();
                drag_drop_paths.push(PathBuf::from(path.into_owned()));
              }
            }
          }
        }
      }
    }
    drag_drop_paths
  }
}

/// Converts a drag location to the page's coordinates: from the top-left of
/// the web content, in points.
///
/// `location` is in the window's base coordinate system, so it is converted to
/// the webview's own coordinates first. This accounts for where the webview
/// sits in the window, such as a child webview or a webview shrunk by docked
/// Web Inspector.
///
/// The web content can also start below the webview's top edge: when the
/// webview extends under an opaque title bar (a window with a full-size
/// content view), WebKit insets the page by the title bar height. Those
/// insets are subtracted so the position matches the page's `clientX` and
/// `clientY`, which is what Windows and Linux report.
fn drag_position(this: &WryWebView, location: NSPoint) -> (i32, i32) {
  let point = this.convertPoint_fromView(location, None);
  let y = if this.isFlipped() {
    point.y
  } else {
    this.bounds().size.height - point.y
  };
  let (top, left) = content_insets(this);
  ((point.x - left) as i32, (y - top) as i32)
}

/// The top and left insets of the web content within the webview, in points.
fn content_insets(this: &WryWebView) -> (f64, f64) {
  unsafe {
    // <https://developer.apple.com/documentation/webkit/wkwebview/obscuredcontentinsets>
    // Available: macOS 26+
    if this.respondsToSelector(objc2::sel!(obscuredContentInsets)) {
      let insets = this.obscuredContentInsets();
      return (insets.top, insets.left);
    }
    // NOTE: Private API. Before macOS 26, WebKit exposes the automatic title
    // bar inset as `_topContentInset`.
    if this.respondsToSelector(objc2::sel!(_topContentInset)) {
      let top: f64 = objc2::msg_send![this, _topContentInset];
      return (top, 0.0);
    }
  }
  (0.0, 0.0)
}

pub(crate) fn dragging_entered(
  this: &WryWebView,
  drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> NSDragOperation {
  let paths = unsafe { collect_paths(drag_info) };
  let position = drag_position(this, drag_info.draggingLocation());

  let listener = &this.ivars().drag_drop_handler;
  if !listener(DragDropEvent::Enter { paths, position }) {
    // Reject the Wry file drop (invoke the OS default behaviour)
    unsafe { objc2::msg_send![super(this), draggingEntered: drag_info] }
  } else {
    NSDragOperation::Copy
  }
}

pub(crate) fn dragging_updated(
  this: &WryWebView,
  drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> NSDragOperation {
  let position = drag_position(this, drag_info.draggingLocation());

  let listener = &this.ivars().drag_drop_handler;
  if !listener(DragDropEvent::Over { position }) {
    unsafe {
      let os_operation = objc2::msg_send![super(this), draggingUpdated: drag_info];
      if os_operation == NSDragOperation::None {
        // 0 will be returned for a drop on any arbitrary location on the webview.
        // We'll override that with NSDragOperationCopy.
        NSDragOperation::Copy
      } else {
        // A different NSDragOperation is returned when a file is hovered over something like
        // a <input type="file">, so we'll make sure to preserve that behaviour.
        os_operation
      }
    }
  } else {
    NSDragOperation::Copy
  }
}

pub(crate) fn perform_drag_operation(
  this: &WryWebView,
  drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> Bool {
  let paths = unsafe { collect_paths(drag_info) };
  let position = drag_position(this, drag_info.draggingLocation());

  let listener = &this.ivars().drag_drop_handler;
  if !listener(DragDropEvent::Drop { paths, position }) {
    // Reject the Wry drop (invoke the OS default behaviour)
    unsafe { objc2::msg_send![super(this), performDragOperation: drag_info] }
  } else {
    Bool::YES
  }
}

pub(crate) fn dragging_exited(this: &WryWebView, drag_info: &ProtocolObject<dyn NSDraggingInfo>) {
  let listener = &this.ivars().drag_drop_handler;
  if !listener(DragDropEvent::Leave) {
    // Reject the Wry drop (invoke the OS default behaviour)
    unsafe { objc2::msg_send![super(this), draggingExited: drag_info] }
  }
}
