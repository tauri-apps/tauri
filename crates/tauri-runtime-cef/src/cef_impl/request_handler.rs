// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{
  borrow::Cow,
  io::{Cursor, Read},
  sync::{Arc, Mutex},
};

use cef::{rc::*, *};
use dioxus_debug_cell::RefCell;
use http::{
  HeaderMap, HeaderName, HeaderValue,
  header::{CONTENT_RANGE, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ORIGIN},
};
use tauri_runtime::{
  UserEvent,
  webview::{NavigationHandler, UriSchemeProtocolHandler},
  window::WindowId,
};
use tauri_utils::{
  config::{Csp, CspDirectiveSources},
  html::{parse_doc as parse_html, serialize_doc},
};
use url::Url;

use crate::{
  cef_impl::client::{
    DragDropEventTarget, DragDropState, WebDragDropResourceRequestHandler,
    WebDragDropResourceRequestHandlerArgs,
  },
  macros::wrap_with_args,
  runtime::RuntimeContext,
  webview::{CefInitScript, INITIAL_LOAD_URL},
};

type HttpResponse = Arc<RefCell<Option<http::Response<Cursor<Vec<u8>>>>>>;
/// Runs a closure on the runtime's main thread, see [`WebResourceHandler`]. Type-erased so
/// the CEF-side handlers, which are not generic over the user event type, can carry it.
pub(crate) type MainThreadDispatcher = Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;
pub(crate) type SchemeRegistry = Arc<
  Mutex<
    std::collections::HashMap<
      (i32, String),
      (
        String,
        Arc<Box<UriSchemeProtocolHandler>>,
        Arc<Vec<CefInitScript>>,
      ),
    >,
  >,
>;

fn csp_inject_initialization_scripts_hashes(
  existing_csp: String,
  initialization_scripts: &[CefInitScript],
  is_main_frame: bool,
) -> String {
  if initialization_scripts.is_empty() {
    return existing_csp;
  }

  let script_hashes: Vec<String> = initialization_scripts
    .iter()
    .filter(|script| script.runs_in_frame(is_main_frame))
    .map(|s| s.hash.clone())
    .collect();

  if script_hashes.is_empty() {
    return existing_csp;
  }

  let mut csp_map: std::collections::HashMap<String, CspDirectiveSources> =
    Csp::Policy(existing_csp).into();

  let script_src = csp_map
    .entry("script-src".to_string())
    .or_insert_with(|| CspDirectiveSources::List(vec!["'self'".to_string()]));

  script_src.extend(script_hashes);

  Csp::DirectiveMap(csp_map).to_string()
}

fn inject_scripts_into_html_body(
  body: &[u8],
  initialization_scripts: &[CefInitScript],
  is_main_frame: bool,
) -> Option<Vec<u8>> {
  let Ok(body_str) = std::str::from_utf8(body) else {
    return None;
  };

  let document = parse_html(body_str.to_string());

  let head = document.head().unwrap_or_else(|| {
    let html = document.html_root();
    let head = document.tree.new_element("head");
    html.prepend_child(&head);
    head
  });

  for init_script in initialization_scripts
    .iter()
    .rev()
    .filter(|script| script.runs_in_frame(is_main_frame))
  {
    let script = document.tree.new_element("script");
    script.set_text(init_script.script.as_str());
    head.prepend_child(&script);
  }

  // Chromium only pre-scans the first 1024 bytes for an encoding declaration. Keep it
  // ahead of the injected scripts so the document and scripts are decoded as UTF-8,
  // matching the source used for CSP hashes.
  let existing_declaration = document
    .select("meta")
    .nodes()
    .iter()
    .copied()
    .find(|meta| {
      meta.attr("charset").is_some()
        || meta
          .attr("http-equiv")
          .is_some_and(|value| value.trim().eq_ignore_ascii_case("content-type"))
    });

  match existing_declaration {
    // the document declares its encoding, move that declaration back into the pre-scan window
    Some(declaration) => {
      declaration.remove_from_parent();
      head.prepend_child(&declaration);
    }
    // no declaration at all: the assets are served as UTF-8 (this handler parses them as
    // such), so make that explicit instead of leaving it to the fallback encoding
    None => {
      let declaration = document.tree.new_element("meta");
      declaration.set_attr("charset", "utf-8");
      head.prepend_child(&declaration);
    }
  }

  Some(serialize_doc(&document))
}

wrap_with_args! {
  wrap_request_handler => WebRequestHandlerArgs;

  pub struct WebRequestHandler<T: UserEvent> {
    navigation_handler: Option<Arc<NavigationHandler>>,
    frame_event_handler: Option<Arc<crate::FrameEventHandler>>,
    context: RuntimeContext<T>,
    window_id: WindowId,
    webview_id: u32,
    drag_drop_event_target: DragDropEventTarget,
    drag_drop_handler_enabled: bool,
    drag_drop_state: Arc<Mutex<DragDropState>>,
    web_content_process_terminate_handler: Option<Arc<tauri_runtime::webview::OnWebContentProcessTerminateHandler>>,
    certificate_errors: crate::CertificateErrorPolicy,
  }

  impl RequestHandler {
    /// Answers a TLS certificate that does not validate, per
    /// [`CertificateErrorPolicy`](crate::CertificateErrorPolicy).
    ///
    /// Returning 0 hands the error back to Chromium, which shows the SSL interstitial
    /// with its "proceed anyway" link. Cancelling instead means dropping the callback
    /// without continuing it: CEF reads a `false` return as "cancel this request", and
    /// the page gets a network error it cannot click past.
    fn on_certificate_error(
      &self,
      _browser: Option<&mut Browser>,
      cert_error: Errorcode,
      request_url: Option<&CefString>,
      _ssl_info: Option<&mut Sslinfo>,
      _callback: Option<&mut Callback>,
    ) -> ::std::os::raw::c_int {
      match self.certificate_errors {
        crate::CertificateErrorPolicy::ChromeInterstitial => 0,
        crate::CertificateErrorPolicy::Cancel => {
          // The URL can carry credentials and tokens, so only its origin is logged.
          let origin = request_url
            .map(ToString::to_string)
            .and_then(|url| url::Url::parse(&url).ok())
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_else(|| "an unknown origin".to_string());
          log::warn!(
            "cancelling a request to {origin}: its TLS certificate did not validate \
             (Chromium error {cert_error:?}), and the runtime is set to \
             CertificateErrorPolicy::Cancel"
          );
          1
        }
      }
    }
    fn on_render_process_terminated(
      &self,
      browser: Option<&mut Browser>,
      status: TerminationStatus,
      error_code: ::std::os::raw::c_int,
      error_string: Option<&CefString>,
    ) {
      let mut frame = browser.as_ref().and_then(|browser| browser.main_frame());
      crate::frame::emit_frame_event(&self.frame_event_handler, browser, frame.as_mut(), crate::FrameEventKind::RendererTerminated);
      if let Some(handler) = &self.web_content_process_terminate_handler {
        handler(tauri_runtime::webview::WebContentProcessTermination {
          reason: termination_reason(status),
          error_code: Some(error_code),
          error_string: error_string.map(ToString::to_string),
        });
      }
    }

    fn on_before_browse(
      &self,
      browser: Option<&mut Browser>,
      frame: Option<&mut Frame>,
      request: Option<&mut Request>,
      _user_gesture: ::std::os::raw::c_int,
      _is_redirect: ::std::os::raw::c_int,
    ) -> ::std::os::raw::c_int {
      let _ = (&self.context, self.window_id, self.webview_id);

      let Some(frame) = frame else {
        return 0;
      };
      let Some(request) = request else {
        return 0;
      };

      let url_str = CefString::from(&request.url()).to_string();

      if url_str == INITIAL_LOAD_URL {
        return 0;
      }

      let Ok(url) = url::Url::parse(&url_str) else {
        return 0;
      };

      // Preserve the portable main-frame policy. Native observers receive only
      // admitted navigations, so a denied navigation cannot strand their barrier.
      if frame.is_main() != 0
        && self.navigation_handler.as_ref().is_some_and(|handler| !handler(&url))
      {
        return 1;
      }
      crate::frame::emit_frame_event(
        &self.frame_event_handler,
        browser,
        Some(frame),
        crate::FrameEventKind::NavigationStarted { url },
      );
      0
    }

    fn resource_request_handler(
      &self,
      _browser: Option<&mut Browser>,
      _frame: Option<&mut Frame>,
      _request: Option<&mut Request>,
      _is_navigation: ::std::os::raw::c_int,
      _is_download: ::std::os::raw::c_int,
      _request_initiator: Option<&CefString>,
      _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
    ) -> Option<ResourceRequestHandler> {
      // The handler only intercepts the drag-drop bridge requests; when the
      // bridge is disabled it would pass every request straight through, so skip
      // building (and cloning the context + state into) a handler that CEF calls
      // for every subresource/fetch/XHR the page makes.
      if !self.drag_drop_handler_enabled {
        return None;
      }

      Some(WebDragDropResourceRequestHandler::build(
        WebDragDropResourceRequestHandlerArgs {
          context: self.context.clone(),
          window_id: self.window_id,
          webview_id: self.webview_id,
          drag_drop_event_target: self.drag_drop_event_target,
          drag_drop_handler_enabled: self.drag_drop_handler_enabled,
          drag_drop_state: self.drag_drop_state.clone(),
        },
      ))
    }
  }
}

wrap_with_args! {
  wrap_resource_handler => WebResourceHandlerArgs;

  pub struct WebResourceHandler {
    webview_label: String,
    handler: Arc<Box<UriSchemeProtocolHandler>>,
    initialization_scripts: Arc<Vec<CefInitScript>>,
    // Whether the document this response is loaded into is the main frame. Scripts flagged
    // `for_main_frame_only` are skipped for subframes - the isolation iframe most notably -
    // matching both the wry runtime and the guard in the document-start script we register
    // over CDP for documents that are not served by a custom protocol.
    is_main_frame: bool,
    // Serialized origin of the main frame that initiated this request, captured
    // browser-side in the scheme handler factory. The renderer can issue an IPC
    // request before its execution context is fully wired to the loader; in
    // that window Chromium tags the request with `Origin: null` even though the
    // document already has a proper origin. We use this to repair the `Origin`
    // header in that case. `None` when the initiator is not the (non-opaque)
    // main frame, so sandboxed/subframe `Origin: null` requests are left as-is.
    initiator_origin: Option<String>,
    // Runs the protocol handler on the main thread, see `process_request`.
    main_thread: MainThreadDispatcher,
    // Filled in by the responder on the main thread, read back on the IO thread.
    response: HttpResponse,
  }

  impl ResourceHandler {
    /// Answers a request for a custom scheme with the app's protocol handler.
    ///
    /// CEF calls this on its IO thread; the handler is run on the main thread instead,
    /// which is where the wry runtime's handlers run (the platform webviews call their
    /// scheme handlers there) and what Tauri relies on. The `ipc` handler runs the invoked
    /// command while holding the plugin store lock, and the event loop takes that lock to
    /// deliver `RunEvent`s, so a command that waits on the main thread — a menu or tray
    /// command, say — deadlocks with it from any other thread. And the objects those
    /// commands create or drop, an `NSStatusItem` for one, are main-thread only.
    ///
    /// `responder` is safe to call from any thread, so a handler that responds
    /// asynchronously from a thread of its own keeps working.
    fn process_request(
      &self,
      request: Option<&mut Request>,
      callback: Option<&mut Callback>,
    ) -> ::std::os::raw::c_int {
      let Some(request) = request else { return 0 };
      let Some(callback) = callback else { return 0 };

      let url = CefString::from(&request.url()).to_string();
      let url = Url::parse(&url).ok();

      if let Some(url) = url {
        let callback = ThreadSafe(callback.clone());
        let response_store = ThreadSafe(self.response.clone());
        let initialization_scripts = self.initialization_scripts.clone();
        let is_main_frame = self.is_main_frame;
        let responder = Box::new(move |response: http::Response<Cow<'static, [u8]>>| {
          let is_html = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|ct| ct.to_str().ok())
            .map(|ct| ct.to_lowercase().starts_with("text/html"))
            .unwrap_or(false);

          let (parts, body) = response.into_parts();
          let body_bytes = body.into_owned();
          let body_bytes = if is_html {
            inject_scripts_into_html_body(&body_bytes, &initialization_scripts, is_main_frame)
              .unwrap_or(body_bytes)
          } else {
            body_bytes
          };

          let mut response = http::Response::from_parts(parts, Cursor::new(body_bytes));

          if let Some(csp) = response.headers_mut().get_mut(CONTENT_SECURITY_POLICY) {
            let csp_string = csp.to_str().unwrap_or_default().to_string();
            let new_csp = csp_inject_initialization_scripts_hashes(
              csp_string,
              &initialization_scripts,
              is_main_frame,
            );
            if let Ok(new_csp) = HeaderValue::from_str(&new_csp) {
              *csp = new_csp;
            }
          }

          response_store.into_owned().borrow_mut().replace(response);

          let callback = callback.into_owned();
          callback.cont();
        });

        let label = self.webview_label.clone();
        let handler = self.handler.clone();

        let data = read_request_body(request);
        let mut headers = get_request_headers(request);

        // The renderer can issue an IPC request before its execution context is
        // fully wired to the loader; in that window Chromium sends the request
        // with `Origin: null` even though the document already has a real
        // origin. Repair it from the initiating main frame's URL, which the
        // browser process tracks reliably. Only done when the renderer sent no
        // origin or a literal `null`, so a correct renderer-sent origin always
        // wins.
        if let Some(initiator_origin) = &self.initiator_origin {
          let origin_missing_or_null = headers
            .get(ORIGIN)
            .map(|value| value.as_bytes() == b"null")
            .unwrap_or(true);
          if origin_missing_or_null && let Ok(value) = HeaderValue::from_str(initiator_origin) {
            headers.insert(ORIGIN, value);
          }
        }

        let method_str = CefString::from(&request.method()).to_string();
        let method = http::Method::from_bytes(method_str.as_bytes()).unwrap_or(http::Method::GET);

        (self.main_thread)(Box::new(move || {
          let mut http_request = http::Request::builder()
            .method(method)
            .uri(url.as_str())
            .body(data)
            .unwrap();
          *http_request.headers_mut() = headers;
          // handler is Arc<Box<UriSchemeProtocol>>, so we need to dereference to call it
          (**handler)(&label, http_request, responder);
        }));
        1
      } else {
        0
      }
    }

    /// CEF serves a `Range` request itself: after `process_request` it skips to the first
    /// requested byte and fails the request with `ERR_REQUEST_RANGE_NOT_SATISFIABLE` unless
    /// exactly that many bytes are reported skipped. See `skip_body` for partial bodies.
    fn skip(
      &self,
      bytes_to_skip: i64,
      bytes_skipped: Option<&mut i64>,
      _callback: Option<&mut ResourceSkipCallback>,
    ) -> ::std::os::raw::c_int {
      let Some(bytes_skipped) = bytes_skipped else {
        return 0;
      };
      let skipped = self
        .response
        .borrow_mut()
        .as_mut()
        .and_then(|response| skip_body(response, bytes_to_skip));
      match skipped {
        Some(count) => {
          *bytes_skipped = count;
          1
        }
        None => {
          *bytes_skipped = sys::cef_errorcode_t::ERR_REQUEST_RANGE_NOT_SATISFIABLE as i64;
          0
        }
      }
    }

    fn read(
      &self,
      data_out: *mut u8,
      bytes_to_read: ::std::os::raw::c_int,
      bytes_read: Option<&mut ::std::os::raw::c_int>,
      _callback: Option<&mut ResourceReadCallback>,
    ) -> ::std::os::raw::c_int {
      let Ok(bytes_to_read) = usize::try_from(bytes_to_read) else {
        return 0;
      };
      let data_out = unsafe { std::slice::from_raw_parts_mut(data_out, bytes_to_read) };
      let count = self
        .response
        .borrow_mut()
        .as_mut()
        .and_then(|response| response.body_mut().read(data_out).ok())
        .unwrap_or(0);
      if let Some(bytes_read) = bytes_read {
        let Ok(count) = count.try_into() else {
          return 0;
        };
        *bytes_read = count;
        if count > 0 {
          return 1;
        }
      }
      0
    }

    fn response_headers(
      &self,
      response: Option<&mut Response>,
      response_length: Option<&mut i64>,
      redirect_url: Option<&mut CefString>,
    ) {
      let (Some(response), Some(response_data)) = (response, &*self.response.borrow()) else {
        return;
      };

      response.set_status(response_data.status().as_u16() as i32);
      let mut content_type = None;

      // Set response headers and remember the MIME type for CEF.
      for (name, value) in response_data.headers() {
        let Ok(value) = value.to_str() else {
          continue;
        };

        response.set_header_by_name(Some(&name.as_str().into()), Some(&value.into()), 0);

        if name == CONTENT_TYPE {
          content_type.replace(value.to_string());
        }
      }

      response.set_header_by_name(Some(&"Cache-Control".into()), Some(&"no-store".into()), 1);

      let mime_type = content_type
        .as_ref()
        .and_then(|t| t.split(';').next())
        .map(str::trim)
        .unwrap_or("text/plain");
      response.set_mime_type(Some(&mime_type.into()));

      if let Some(length) = response_length {
        *length = body_length(response_data);
      }

      if let Some(redirect_url) = redirect_url {
        let _ = std::mem::take(redirect_url);
      }
    }
  }
}

wrap_scheme_handler_factory! {
  pub struct UriSchemeHandlerFactory {
    registry: SchemeRegistry,
    scheme: String,
    main_thread: MainThreadDispatcher,
  }

  impl SchemeHandlerFactory {
    fn create(
      &self,
      browser: Option<&mut Browser>,
      frame: Option<&mut Frame>,
      _scheme_name: Option<&CefString>,
      _request: Option<&mut Request>,
    ) -> Option<ResourceHandler> {
      let (webview_label, handler, initialization_scripts) = match browser {
        Some(browser) => {
          let id = browser.identifier();

          // get handler from our regsitry based on browser ID and scheme
          self
            .registry
            .lock()
            .unwrap()
            .get(&(id, self.scheme.clone()))
            .cloned()?
        }
        // `browser`/`frame` are null for requests that do not originate from a
        // browser: service worker (main script and update) fetches and
        // CefURLRequest. Returning `None` here would fall through to the
        // network service, where `{scheme}.localhost` resolves to loopback and
        // the connection is refused — which is exactly how service worker
        // registration on a custom-protocol origin used to fail with "An
        // unknown error occurred when fetching the script.".
        //
        // Every registry entry for a given scheme wraps the same app-level
        // `UriSchemeProtocolHandler`, so any live entry can serve the request;
        // only the webview label differs, and asset serving does not depend on
        // it. Initialization scripts are per-document injections, meaningless
        // without a browser, so they are not applied on this path.
        None => {
          let (webview_label, handler, _) = self
            .registry
            .lock()
            .unwrap()
            .iter()
            .find(|((_, scheme), _)| *scheme == self.scheme)
            .map(|(_, entry)| entry.clone())?;
          (webview_label, handler, Arc::new(Vec::new()))
        }
      };

      // A subframe navigation is the only case we can positively identify here, so anything
      // else (a null frame included) keeps the main frame behavior of injecting everything.
      let is_main_frame = frame.as_ref().map(|frame| frame.is_main() == 1).unwrap_or(true);

      // Capture the initiating main frame's origin so `process_request` can
      // repair a racy `Origin: null` header. Restricted to the main frame: it
      // is never an opaque-origin (sandboxed) document in a Tauri webview, so
      // upgrading its origin is safe; subframes are intentionally left alone.
      let initiator_origin = frame
        .filter(|frame| frame.is_main() == 1)
        .map(|frame| CefString::from(&frame.url()).to_string())
        .and_then(|url| Url::parse(&url).ok())
        .map(|url| url.origin().ascii_serialization())
        .filter(|origin| origin != "null");

      Some(WebResourceHandler::build(WebResourceHandlerArgs {
        webview_label,
        handler,
        initialization_scripts,
        is_main_frame,
        initiator_origin,
        main_thread: self.main_thread.clone(),
        response: Arc::new(RefCell::new(None)),
      }))
    }
  }
}

struct ThreadSafe<T>(T);

impl<T> ThreadSafe<T> {
  fn into_owned(self) -> T {
    self.0
  }
}

unsafe impl<T> Send for ThreadSafe<T> {}
unsafe impl<T> Sync for ThreadSafe<T> {}

/// Skips `bytes_to_skip` bytes of the resource and returns that count, or `None` when the
/// body does not reach that far.
///
/// The app's protocol handler also sees the `Range` header and may already answer with the
/// partial body (`206` with `Content-Range: bytes <start>-<end>/<total>`, as
/// `examples/streaming` does). That body begins at `<start>`, so only the bytes between
/// `<start>` and the requested offset are dropped.
fn skip_body(response: &mut http::Response<Cursor<Vec<u8>>>, bytes_to_skip: i64) -> Option<i64> {
  // CEF only asks for a positive count, and reads `1` with zero bytes skipped as "pending".
  let offset = u64::try_from(bytes_to_skip)
    .ok()
    .filter(|&offset| offset > 0)?;
  let body_start = content_range_start(response.headers()).unwrap_or(0);
  let body = response.body_mut();
  let position = body
    .position()
    .checked_add(offset.checked_sub(body_start)?)?;
  if position > body.get_ref().len() as u64 {
    return None;
  }
  body.set_position(position);
  Some(bytes_to_skip)
}

/// The first byte of `Content-Range: bytes <start>-<end>/<total>`.
fn content_range_start(headers: &HeaderMap) -> Option<u64> {
  let value = headers.get(CONTENT_RANGE)?.to_str().ok()?;
  let (start, _) = value.trim().strip_prefix("bytes ")?.split_once('-')?;
  start.trim().parse().ok()
}

/// The bytes `read` will deliver. An empty body reports an unknown length so the app's
/// `Content-Length` header stands, which keeps HEAD responses intact.
fn body_length(response: &http::Response<Cursor<Vec<u8>>>) -> i64 {
  let body = response.body();
  let len = body.get_ref().len() as u64;
  if len == 0 {
    return -1;
  }
  i64::try_from(len.saturating_sub(body.position())).unwrap_or(-1)
}

fn read_request_body(request: &mut Request) -> Vec<u8> {
  let mut body = Vec::new();

  if let Some(post_data) = request.post_data() {
    let mut elements = vec![None; post_data.element_count()];
    post_data.elements(Some(&mut elements));
    for element in elements.into_iter().flatten() {
      match element.get_type().as_ref() {
        sys::cef_postdataelement_type_t::PDE_TYPE_BYTES => {
          let size = element.bytes_count();
          if size > 0 {
            let mut buf = vec![0u8; size];
            // Copy bytes into our buffer
            let copied = element.bytes(size, buf.as_mut_ptr());
            // Safety: CEF promises it wrote `copied` bytes into buf
            unsafe {
              buf.set_len(copied);
            }
            body.extend(buf);
          }
        }
        sys::cef_postdataelement_type_t::PDE_TYPE_FILE => {
          // Read file from disk
          let file_path = CefString::from(&element.file()).to_string();
          if let Ok(mut file) = std::fs::File::open(&file_path) {
            use std::io::Read;
            let mut buf = Vec::new();
            if file.read_to_end(&mut buf).is_ok() {
              body.extend(buf);
            }
          }
        }
        _ => {}
      }
    }
  }

  body
}

fn get_request_headers(request: &mut Request) -> HeaderMap {
  let mut headers = HeaderMap::new();

  let mut map = CefStringMultimap::new();

  request.header_map(Some(&mut map));

  // Iterate through all entries
  for (name, value) in map {
    for v in value {
      headers.append(
        HeaderName::from_bytes(name.as_bytes()).unwrap(),
        HeaderValue::from_str(&v).unwrap(),
      );
    }
  }

  headers
}

// ==== Renderer termination boundary ====

fn termination_reason(
  status: TerminationStatus,
) -> tauri_runtime::webview::WebContentProcessTerminationReason {
  use tauri_runtime::webview::WebContentProcessTerminationReason as Reason;
  match status {
    TerminationStatus::ABNORMAL_TERMINATION => Reason::Abnormal,
    TerminationStatus::PROCESS_WAS_KILLED => Reason::Killed,
    TerminationStatus::PROCESS_CRASHED => Reason::Crashed,
    TerminationStatus::PROCESS_OOM => Reason::OutOfMemory,
    TerminationStatus::LAUNCH_FAILED => Reason::LaunchFailed,
    TerminationStatus::INTEGRITY_FAILURE => Reason::IntegrityFailure,
    _ => Reason::Unknown,
  }
}

#[cfg(test)]
mod termination_tests {
  use super::*;
  use tauri_runtime::webview::WebContentProcessTerminationReason as Reason;

  #[test]
  fn preserves_every_cef_termination_reason() {
    for (status, expected) in [
      (TerminationStatus::ABNORMAL_TERMINATION, Reason::Abnormal),
      (TerminationStatus::PROCESS_WAS_KILLED, Reason::Killed),
      (TerminationStatus::PROCESS_CRASHED, Reason::Crashed),
      (TerminationStatus::PROCESS_OOM, Reason::OutOfMemory),
      (TerminationStatus::LAUNCH_FAILED, Reason::LaunchFailed),
      (
        TerminationStatus::INTEGRITY_FAILURE,
        Reason::IntegrityFailure,
      ),
      (TerminationStatus::NUM_VALUES, Reason::Unknown),
    ] {
      assert_eq!(termination_reason(status), expected);
    }
  }
}

#[cfg(test)]
mod range_tests {
  use super::*;

  fn resource(content_range: Option<&str>, len: usize) -> http::Response<Cursor<Vec<u8>>> {
    let mut builder = http::Response::builder();
    if let Some(content_range) = content_range {
      builder = builder.status(206).header(CONTENT_RANGE, content_range);
    }
    builder
      .body(Cursor::new((0..len).map(|i| i as u8).collect()))
      .unwrap()
  }

  #[test]
  fn skips_into_a_whole_resource() {
    let mut response = resource(None, 20);
    assert_eq!(body_length(&response), 20);
    assert_eq!(skip_body(&mut response, 5), Some(5));
    assert_eq!(body_length(&response), 15);
    let mut rest = Vec::new();
    response.body_mut().read_to_end(&mut rest).unwrap();
    assert_eq!(rest[0], 5);
  }

  #[test]
  fn skips_to_the_end_but_not_past_it() {
    let mut response = resource(None, 20);
    assert_eq!(skip_body(&mut response, 21), None);
    assert_eq!(response.body().position(), 0);
    assert_eq!(skip_body(&mut response, 20), Some(20));
    assert_eq!(body_length(&response), 0);
  }

  #[test]
  fn partial_body_starts_at_its_content_range() {
    let mut response = resource(Some("bytes 1000-1999/5000"), 1000);
    assert_eq!(skip_body(&mut response, 1000), Some(1000));
    assert_eq!(response.body().position(), 0);
    assert_eq!(body_length(&response), 1000);

    let mut response = resource(Some("bytes 1000-1999/5000"), 1000);
    assert_eq!(skip_body(&mut response, 1300), Some(1300));
    assert_eq!(response.body().position(), 300);
    assert_eq!(body_length(&response), 700);
  }

  #[test]
  fn rejects_offsets_outside_a_partial_body() {
    let mut response = resource(Some("bytes 1000-1999/5000"), 1000);
    assert_eq!(skip_body(&mut response, 999), None);
    assert_eq!(skip_body(&mut response, 2001), None);
    assert_eq!(response.body().position(), 0);
  }

  #[test]
  fn rejects_counts_cef_never_asks_for() {
    let mut response = resource(None, 20);
    assert_eq!(skip_body(&mut response, 0), None);
    assert_eq!(skip_body(&mut response, -1), None);
  }

  #[test]
  fn skips_after_a_partial_read() {
    let mut response = resource(None, 20);
    let mut head = [0; 4];
    response.body_mut().read_exact(&mut head).unwrap();
    assert_eq!(skip_body(&mut response, 6), Some(6));
    assert_eq!(response.body().position(), 10);
    assert_eq!(body_length(&response), 10);
  }

  #[test]
  fn empty_body_keeps_an_unknown_length() {
    assert_eq!(body_length(&resource(None, 0)), -1);
  }
}
