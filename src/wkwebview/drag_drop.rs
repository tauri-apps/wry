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
use objc2_foundation::{NSArray, NSRect, NSString, NSURL};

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

/// Calls the app's drag drop handler. `None` when the app installed none.
fn call_handler(this: &WryWebView, event: impl FnOnce() -> DragDropEvent) -> Option<bool> {
  this
    .ivars()
    .drag_drop_handler
    .as_ref()
    .map(|handler| handler(event()))
}

pub(crate) fn dragging_entered(
  this: &WryWebView,
  drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> NSDragOperation {
  let dl = drag_info.draggingLocation();
  let frame: NSRect = this.frame();
  let position = (dl.x as i32, (frame.size.height - dl.y) as i32);

  let handled = call_handler(this, || DragDropEvent::Enter {
    paths: unsafe { collect_paths(drag_info) },
    position,
  });
  if handled != Some(true) {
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
  let dl = drag_info.draggingLocation();
  let frame: NSRect = this.frame();
  let position = (dl.x as i32, (frame.size.height - dl.y) as i32);

  let handled = call_handler(this, || DragDropEvent::Over { position });
  if handled != Some(true) {
    unsafe {
      let os_operation = objc2::msg_send![super(this), draggingUpdated: drag_info];
      // Without a drag drop handler, WebKit's answer stands: `None` where the page refuses the drop, so the
      // pointer shows no "copy" badge there (tauri-apps/wry#1967).
      if handled.is_some() && os_operation == NSDragOperation::None {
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
  let dl = drag_info.draggingLocation();
  let frame: NSRect = this.frame();
  let position = (dl.x as i32, (frame.size.height - dl.y) as i32);

  let handled = call_handler(this, || DragDropEvent::Drop {
    paths: unsafe { collect_paths(drag_info) },
    position,
  });
  if handled != Some(true) {
    // Reject the Wry drop (invoke the OS default behaviour)
    unsafe { objc2::msg_send![super(this), performDragOperation: drag_info] }
  } else {
    Bool::YES
  }
}

pub(crate) fn dragging_exited(this: &WryWebView, drag_info: &ProtocolObject<dyn NSDraggingInfo>) {
  if call_handler(this, || DragDropEvent::Leave) != Some(true) {
    // Reject the Wry drop (invoke the OS default behaviour)
    unsafe { objc2::msg_send![super(this), draggingExited: drag_info] }
  }
}
