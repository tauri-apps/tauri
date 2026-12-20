// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::cell::Cell;
use std::ptr::NonNull;

thread_local! {
  static BROKER: Cell<Option<NonNull<u8>>> = const { Cell::new(None) };
}

/// Run the application's entry point with the sandbox information supplied by
/// the matching Chromium bootstrap executable.
///
/// # Safety
///
/// The pointer must be supplied by CEF's Windows bootstrap and remain valid
/// until the callback returns. The callback must run CEF startup and shutdown
/// on this thread before returning.
pub unsafe fn with_windows_bootstrap<R>(broker: NonNull<u8>, run: impl FnOnce() -> R) -> R {
  struct Clear;
  impl Drop for Clear {
    fn drop(&mut self) {
      BROKER.set(None);
    }
  }

  assert!(BROKER.get().is_none(), "CEF bootstrap entry cannot be nested");
  BROKER.set(Some(broker));
  let _clear = Clear;
  run()
}

pub(crate) fn broker() -> *mut u8 {
  BROKER.get().map_or_else(std::ptr::null_mut, NonNull::as_ptr)
}
