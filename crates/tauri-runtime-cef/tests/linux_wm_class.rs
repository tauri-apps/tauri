// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! The X11 `WM_CLASS` of a CEF window must name the application so window managers can target
//! it by class (tauri-apps/tauri#16474). GTK4 no longer derives the program name from `argv[0]`
//! the way GTK3 did, so the runtime defaults it to the binary name; this test creates a real
//! window through the runtime and reads the property back over X11.

#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use tauri_runtime::{
  RunEvent, Runtime, RuntimeHandle, RuntimeInitArgs,
  window::{PendingWindow, RawWindow, WindowBuilder},
};
#[cfg(target_os = "linux")]
use tauri_runtime_cef::{Cef, CefRuntime, SandboxPolicy, WindowBuilderWrapper};

/// Returns the `WM_CLASS` of the window owned by this process whose `_NET_WM_PID` matches, as
/// its two NUL-separated fields, or `None` while no such window is mapped yet.
#[cfg(target_os = "linux")]
fn wm_class_of_process_window() -> Option<(String, String)> {
  unsafe {
    let xlib = x11_dl::xlib::Xlib::open().expect("X11 library");
    let display = (xlib.XOpenDisplay)(std::ptr::null());
    if display.is_null() {
      return None;
    }
    let pid_atom = (xlib.XInternAtom)(display, c"_NET_WM_PID".as_ptr() as *const _, 0);
    let class_atom = (xlib.XInternAtom)(display, c"WM_CLASS".as_ptr() as *const _, 0);
    let root = (xlib.XRootWindow)(display, (xlib.XDefaultScreen)(display));

    unsafe fn property(
      xlib: &x11_dl::xlib::Xlib,
      display: *mut x11_dl::xlib::Display,
      window: u64,
      atom: u64,
    ) -> (i32, i32, u64, *mut u8) {
      unsafe {
        let mut type_: u64 = 0;
        let mut nitems: i32 = 0;
        let mut bytes_after: u64 = 0;
        let mut format: u64 = 0;
        let mut data: *mut u8 = std::ptr::null_mut();
        let status = (xlib.XGetWindowProperty)(
          display,
          window,
          atom,
          0,
          1024,
          0,
          0,
          &mut type_,
          &mut nitems,
          &mut bytes_after,
          &mut format,
          &mut data,
        );
        (status, nitems, bytes_after, data)
      }
    }

    unsafe fn read_class(
      xlib: &x11_dl::xlib::Xlib,
      display: *mut x11_dl::xlib::Display,
      window: u64,
      class_atom: u64,
    ) -> Option<(String, String)> {
      unsafe {
        let (status, nitems, bytes_after, data) = property(xlib, display, window, class_atom);
        // x11-dl's `XGetWindowProperty` splits the item count across two out-parameters; the
        // property's byte length is their sum (verified against `xprop`).
        let len = nitems.max(0) as usize + bytes_after as usize;
        if status != 0 || data.is_null() || len <= 1 {
          return None;
        }
        let bytes = std::slice::from_raw_parts(data, len);
        let value = String::from_utf8_lossy(bytes).replace('\0', "\u{1}");
        let mut fields = value.split('\u{1}');
        let instance = fields.next().unwrap_or_default().to_string();
        let class = fields.next().unwrap_or_default().to_string();
        Some((instance, class))
      }
    }

    unsafe fn find(
      xlib: &x11_dl::xlib::Xlib,
      display: *mut x11_dl::xlib::Display,
      window: u64,
      pid_atom: u64,
      class_atom: u64,
    ) -> Option<(String, String)> {
      unsafe {
        let (pid_status, pid_nitems, _pid_after, pid_data) =
          property(xlib, display, window, pid_atom);
        if pid_status == 0
          && pid_nitems >= 1
          && !pid_data.is_null()
          && *(pid_data as *const u32) == std::process::id()
        {
          let class = read_class(xlib, display, window, class_atom);
          if class.is_some() {
            (xlib.XFree)(pid_data as *mut _);
            return class;
          }
        }
        if !pid_data.is_null() {
          (xlib.XFree)(pid_data as *mut _);
        }
        let mut root_return: u64 = 0;
        let mut parent: u64 = 0;
        let mut children: *mut u64 = std::ptr::null_mut();
        let mut nchildren: u32 = 0;
        if (xlib.XQueryTree)(
          display,
          window,
          &mut root_return,
          &mut parent,
          &mut children,
          &mut nchildren,
        ) == 0
        {
          return None;
        }
        let mut result = None;
        for i in 0..nchildren as usize {
          result = find(xlib, display, *children.add(i), pid_atom, class_atom);
          if result.is_some() {
            break;
          }
        }
        if !children.is_null() {
          (xlib.XFree)(children as *mut _);
        }
        result
      }
    }

    let result = find(&xlib, display, root, pid_atom, class_atom);
    (xlib.XCloseDisplay)(display);
    result
  }
}

// CEF relaunches this very binary for its helper processes (GPU, renderer, ...), and the
// default test harness would reject their `--type=` argument, so the test owns `main`.
#[cfg(target_os = "linux")]
fn main() {
  if std::env::args().any(|arg| arg.starts_with("--type=")) {
    tauri_runtime_cef::run_cef_helper_process();
    return;
  }
  window_has_wm_class();
}

// The target has no test harness, so it still needs an entry point elsewhere.
#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn window_has_wm_class() {
  if std::env::var_os("DISPLAY").is_none() {
    eprintln!("skipping: no X11 DISPLAY");
    return;
  }

  let expected = std::env::current_exe()
    .expect("current exe")
    .file_name()
    .expect("file name")
    .to_string_lossy()
    .into_owned();

  let runtime = CefRuntime::<()>::new_any_thread(RuntimeInitArgs {
    app_id: Some("com.example.wm-class-test".to_string()),
    identifier: "com.example.wm-class-test".to_string(),
    custom_schemes: Vec::new(),
    // Containers and CI images often cannot provide the Chromium sandbox (here the test
    // runs as root), and the sandbox is irrelevant to the window class.
    runtime_init_attrs: Cef::default().sandbox(SandboxPolicy::Disabled),
  })
  .expect("CEF runtime");

  let handle = runtime.handle();
  let (result_tx, result_rx) = std::sync::mpsc::channel();

  runtime.run(move |event| {
    if !matches!(event, RunEvent::Ready) {
      return;
    }
    let pending =
      PendingWindow::new(WindowBuilderWrapper::new(), "wm-class").expect("pending window");
    let result: std::result::Result<(String, String), String> = handle
      .create_window(pending, None::<fn(RawWindow<'_>)>)
      .map(|window| window.id)
      .map_err(|err| err.to_string())
      .and_then(|_window_id| {
        // The window is mapped synchronously by `create_window`, but the property may take a
        // moment to land on the server, so give it a bounded amount of time to show up.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
          if let Some(class) = wm_class_of_process_window() {
            return Ok(class);
          }
          if Instant::now() >= deadline {
            return Err("WM_CLASS never appeared".to_string());
          }
          std::thread::sleep(Duration::from_millis(50));
        }
      });
    result_tx.send(result).unwrap();
    handle.request_exit(0).unwrap();
  });

  let result = result_rx
    .recv()
    .expect("the event loop reported before exiting");
  let (instance, class) = result.expect("window WM_CLASS");
  assert_eq!(
    instance, expected,
    "WM_CLASS instance must be the binary name"
  );
  assert_eq!(class, expected, "WM_CLASS class must be the binary name");
}
