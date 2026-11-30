// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Utilities for unit testing on Tauri applications.
//!
//! # Stability
//!
//! This module is unstable.
//!
//! # Examples
//!
//! ```rust
//! use tauri::test::{mock_builder, mock_context, noop_assets};
//!
//! #[tauri::command]
//! fn ping() -> &'static str {
//!     "pong"
//! }
//!
//! fn create_app<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::App<R> {
//!     builder
//!         .invoke_handler(tauri::generate_handler![ping])
//!         // remove the string argument to use your app's config file
//!         .build(tauri::generate_context!("test/fixture/src-tauri/tauri.conf.json"))
//!         .expect("failed to build app")
//! }
//!
//! fn main() {
//!     // Use `tauri::Builder::default()` to use the default runtime rather than the `MockRuntime`;
//!     // let app = create_app(tauri::Builder::default());
//!     let app = create_app(mock_builder());
//!     let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
//!
//!     // run the `ping` command and assert it returns `pong`
//!     let res = tauri::test::get_ipc_response(
//!         &webview,
//!         tauri::webview::InvokeRequest {
//!             cmd: "ping".into(),
//!             callback: tauri::ipc::CallbackFn(0),
//!             error: tauri::ipc::CallbackFn(1),
//!             // alternatively use "tauri://localhost"
//!             url: "http://tauri.localhost".parse().unwrap(),
//!             body: tauri::ipc::InvokeBody::default(),
//!             headers: Default::default(),
//!             invoke_key: tauri::test::INVOKE_KEY.to_string(),
//!         },
//!     ).map(|b| b.deserialize::<String>().unwrap());
//! }
//! ```

#![allow(unused_variables)]

mod mock_runtime;
pub use mock_runtime::*;
use serde::Serialize;
use serialize_to_javascript::DefaultTemplate;

use std::{borrow::Cow, collections::HashMap, fmt::Debug};

use crate::{
  App, Assets, Builder, Context, Pattern, Runtime, Webview,
  ipc::{InvokeError, InvokeResponse, InvokeResponseBody},
  webview::InvokeRequest,
};
use tauri_utils::{
  acl::resolved::Resolved,
  assets::{AssetKey, AssetsIter, CspHash},
  config::{AppConfig, Config},
};

/// The invoke key used for tests.
pub const INVOKE_KEY: &str = "__invoke-key__";

/// An empty [`Assets`] implementation.
pub struct NoopAsset {
  assets: HashMap<String, Vec<u8>>,
  csp_hashes: Vec<CspHash<'static>>,
}

impl<R: Runtime> Assets<R> for NoopAsset {
  fn get(&self, key: &AssetKey) -> Option<Cow<'_, [u8]>> {
    None
  }

  fn iter(&self) -> Box<AssetsIter<'_>> {
    Box::new(
      self
        .assets
        .iter()
        .map(|(k, b)| (Cow::Borrowed(k.as_str()), Cow::Borrowed(b.as_slice()))),
    )
  }

  fn csp_hashes(&self, html_path: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
    Box::new(self.csp_hashes.iter().copied())
  }
}

/// Creates a new empty [`Assets`] implementation.
pub fn noop_assets() -> NoopAsset {
  NoopAsset {
    assets: Default::default(),
    csp_hashes: Default::default(),
  }
}

/// Creates a new [`crate::Context`] for testing.
pub fn mock_context<R: Runtime, A: Assets<R>>(assets: A) -> crate::Context<R> {
  Context {
    config: Config {
      schema: None,
      product_name: Default::default(),
      main_binary_name: Default::default(),
      version: Default::default(),
      identifier: Default::default(),
      app: AppConfig {
        with_global_tauri: Default::default(),
        windows: Vec::new(),
        security: Default::default(),
        tray_icon: None,
        macos_private_api: false,
        enable_gtk_app_id: false,
        app_directories_override: None,
        android_tauri_protocol_hostname: None,
      },
      bundle: Default::default(),
      build: Default::default(),
      plugins: Default::default(),
    },
    assets: Box::new(assets),
    default_window_icon: None,
    app_icon: None,
    #[cfg(all(desktop, feature = "tray-icon"))]
    tray_icon: None,
    package_info: crate::PackageInfo {
      name: "test".into(),
      version: "0.1.0".parse().unwrap(),
      authors: "Tauri",
      description: "Tauri test",
      crate_name: "test",
    },
    pattern: Pattern::Brownfield,
    runtime_authority: crate::runtime_authority!(Default::default(), Resolved::default()),
    plugin_global_api_scripts: None,

    #[cfg(dev)]
    config_parent: None,
  }
}

/// Creates a new [`Builder`] using the [`MockRuntime`].
///
/// To use a dummy [`Context`], see [`mock_app`].
///
/// # Examples
///
/// ```rust
/// #[cfg(test)]
/// fn do_something() {
///   let app = tauri::test::mock_builder()
///     // remove the string argument to use your app's config file
///     .build(tauri::generate_context!("test/fixture/src-tauri/tauri.conf.json"))
///     .unwrap();
/// }
/// ```
pub fn mock_builder() -> Builder<MockRuntime> {
  let mut builder = Builder::<MockRuntime>::new().enable_macos_default_menu(false);

  builder.invoke_initialization_script = crate::app::InvokeInitializationScript {
    process_ipc_message_fn: crate::manager::webview::PROCESS_IPC_MESSAGE_FN,
    os_name: std::env::consts::OS,
    fetch_channel_data_command: crate::ipc::channel::FETCH_CHANNEL_DATA_COMMAND,
    invoke_key: INVOKE_KEY,
  }
  .render_default(&Default::default())
  .unwrap()
  .into_string();

  builder.invoke_key = INVOKE_KEY.to_string();

  builder
}

/// Creates a new [`App`] for testing using the [`mock_context`] with a [`noop_assets`].
pub fn mock_app() -> App<MockRuntime> {
  mock_builder().build(mock_context(noop_assets())).unwrap()
}

/// Executes the given IPC message and assert the response matches the expected value.
///
/// # Examples
///
/// ```rust
/// use tauri::test::{mock_builder, mock_context, noop_assets};
///
/// #[tauri::command]
/// fn ping() -> &'static str {
///     "pong"
/// }
///
/// fn create_app<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::App<R> {
///     builder
///         .invoke_handler(tauri::generate_handler![ping])
///         // remove the string argument to use your app's config file
///         .build(tauri::generate_context!("test/fixture/src-tauri/tauri.conf.json"))
///         .expect("failed to build app")
/// }
///
/// fn main() {
///     let app = create_app(mock_builder());
///     let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
///
///     // run the `ping` command and assert it returns `pong`
///     tauri::test::assert_ipc_response(
///         &webview,
///         tauri::webview::InvokeRequest {
///             cmd: "ping".into(),
///             callback: tauri::ipc::CallbackFn(0),
///             error: tauri::ipc::CallbackFn(1),
///             url: if cfg!(any(windows, target_os = "android")) {
///                 "http://tauri.localhost"
///             } else {
///                 "tauri://localhost"
///             }.parse().unwrap(),
///             body: tauri::ipc::InvokeBody::default(),
///             headers: Default::default(),
///             invoke_key: tauri::test::INVOKE_KEY.to_string(),
///         },
///       Ok("pong")
///     );
/// }
/// ```
pub fn assert_ipc_response<
  T: Serialize + Debug + Send + Sync + 'static,
  W: AsRef<Webview<MockRuntime>>,
>(
  webview: &W,
  request: InvokeRequest,
  expected: Result<T, T>,
) {
  let response =
    get_ipc_response(webview, request).map(|b| b.deserialize::<serde_json::Value>().unwrap());
  assert_eq!(
    response,
    expected
      .map(|e| serde_json::to_value(e).unwrap())
      .map_err(|e| serde_json::to_value(e).unwrap())
  );
}

#[allow(clippy::needless_doctest_main)]
/// Executes the given IPC message and get the return value.
///
/// # Examples
///
/// ```rust
/// use tauri::test::{mock_builder, mock_context, noop_assets};
///
/// #[tauri::command]
/// fn ping() -> &'static str {
///     "pong"
/// }
///
/// fn create_app<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::App<R> {
///     builder
///         .invoke_handler(tauri::generate_handler![ping])
///         // remove the string argument to use your app's config file
///         .build(tauri::generate_context!("test/fixture/src-tauri/tauri.conf.json"))
///         .expect("failed to build app")
/// }
///
/// fn main() {
///     let app = create_app(mock_builder());
///     let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
///
///     // run the `ping` command and assert it returns `pong`
///     let res = tauri::test::get_ipc_response(
///         &webview,
///         tauri::webview::InvokeRequest {
///             cmd: "ping".into(),
///             callback: tauri::ipc::CallbackFn(0),
///             error: tauri::ipc::CallbackFn(1),
///             url: if cfg!(any(windows, target_os = "android")) {
///                 "http://tauri.localhost"
///             } else {
///                 "tauri://localhost"
///             }.parse().unwrap(),
///             body: tauri::ipc::InvokeBody::default(),
///             headers: Default::default(),
///             invoke_key: tauri::test::INVOKE_KEY.to_string(),
///         },
///     );
///     assert!(res.is_ok());
///     assert_eq!(res.unwrap().deserialize::<String>().unwrap(), String::from("pong"));
/// }
///```
pub fn get_ipc_response<W: AsRef<Webview<MockRuntime>>>(
  webview: &W,
  request: InvokeRequest,
) -> Result<InvokeResponseBody, serde_json::Value> {
  let (tx, rx) = std::sync::mpsc::sync_channel(1);
  webview.as_ref().clone().on_message(
    request,
    Box::new(move |_window, _cmd, response, _callback, _error| {
      tx.send(response).unwrap();
    }),
  );

  let res = rx.recv().expect("Failed to receive result from command");
  match res {
    InvokeResponse::Ok(b) => Ok(b),
    InvokeResponse::Err(InvokeError(v)) => Err(v),
  }
}

/// An error dispatching a URI scheme request through [MockRuntime].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UriSchemeRequestError {
  /// The request URI has no scheme.
  #[error("the request URI has no scheme")]
  MissingScheme,
  /// The requested scheme is absent from the webview's protocol handlers.
  #[error("URI scheme {0:?} is not registered on this webview")]
  UnregisteredScheme(String),
  /// The mock webview or its runtime has closed.
  #[error("the mock webview has closed")]
  WebviewClosed,
  /// The handler dropped its responder without sending a response.
  #[error("the URI scheme responder was dropped without sending a response")]
  ResponderDropped,
}

/// Dispatches a URI scheme request to a mock webview and awaits its response.
///
/// Use an absolute URI with the registered scheme, such as `probe://localhost/example`.
/// The mock passes the request directly to the handler prepared for this webview.
/// Use the registered scheme on every platform.
///
/// A handler may move its responder into another task or thread. This future waits until
/// the responder sends a response or is dropped. Any HTTP status is returned as part of
/// the response.
///
/// # Examples
///
/// ```rust
/// use tauri::{
///   http::{Request, Response, StatusCode},
///   test::{get_uri_scheme_response, mock_builder, mock_context, noop_assets},
///   WebviewWindowBuilder,
/// };
///
/// # tauri::async_runtime::block_on(async {
/// let app = mock_builder()
///   .register_asynchronous_uri_scheme_protocol("probe", |_, _, responder| {
///     tauri::async_runtime::spawn(async move {
///       responder.respond(Response::new(&b"response"[..]));
///     });
///   })
///   .build(mock_context(noop_assets()))
///   .unwrap();
/// let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
///   .build()
///   .unwrap();
/// let request = Request::get("probe://localhost/example")
///   .body(Vec::new())
///   .unwrap();
/// let response = get_uri_scheme_response(webview.as_ref(), request).await.unwrap();
/// assert_eq!(response.status(), StatusCode::OK);
/// assert_eq!(response.body().as_ref(), b"response");
/// # });
/// ```
pub async fn get_uri_scheme_response(
  webview: &Webview<MockRuntime>,
  request: http::Request<Vec<u8>>,
) -> Result<http::Response<Cow<'static, [u8]>>, UriSchemeRequestError> {
  let (tx, rx) = tokio::sync::oneshot::channel();
  webview.webview.dispatcher.dispatch_uri_scheme_request(
    webview.label(),
    request,
    Box::new(move |response| {
      let _ = tx.send(response);
    }),
  )?;
  rx.await
    .map_err(|_| UriSchemeRequestError::ResponderDropped)
}

#[cfg(test)]
mod tests {
  use std::time::Duration;

  use super::{
    UriSchemeRequestError, get_uri_scheme_response, mock_app, mock_builder, mock_context,
    noop_assets,
  };
  use crate::{
    Manager, WebviewUrl, WebviewWindowBuilder,
    http::{Method, Request, Response, StatusCode},
  };

  #[tokio::test]
  async fn uri_scheme_request_awaits_registered_handler() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let app = mock_builder()
      .manage(AtomicUsize::new(0))
      .register_asynchronous_uri_scheme_protocol("probe", |context, request, responder| {
        assert_eq!(context.webview_label(), "protocol-probe");
        context
          .app_handle()
          .state::<AtomicUsize>()
          .fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.method(), Method::POST);
        assert_eq!(request.uri(), "probe://localhost/example?mode=test");
        assert_eq!(request.headers()["x-probe"], "request");

        tokio::spawn(async move {
          let response = Response::builder()
            .status(StatusCode::UNPROCESSABLE_ENTITY)
            .header("x-probe", "response")
            .body(request.into_body())
            .unwrap();
          responder.respond(response);
        });
      })
      .build(mock_context(noop_assets()))
      .unwrap();
    let uri = "probe://localhost/example?mode=test";
    let url = WebviewUrl::External(uri.parse().unwrap());
    let webview = WebviewWindowBuilder::new(&app, "protocol-probe", url.clone())
      .build()
      .unwrap();
    assert_eq!(app.state::<AtomicUsize>().load(Ordering::SeqCst), 0);

    let request = Request::post(uri)
      .header("x-probe", "request")
      .body(vec![0, 42, 255])
      .unwrap();
    let response = get_uri_scheme_response(webview.as_ref(), request.clone())
      .await
      .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(response.headers()["x-probe"], "response");
    assert_eq!(response.body().as_ref(), &[0, 42, 255]);
    assert_eq!(app.state::<AtomicUsize>().load(Ordering::SeqCst), 1);

    let app_without_protocol = mock_app();
    let webview_without_protocol =
      WebviewWindowBuilder::new(&app_without_protocol, "protocol-probe", url)
        .build()
        .unwrap();
    assert!(matches!(
      get_uri_scheme_response(webview_without_protocol.as_ref(), request).await,
      Err(UriSchemeRequestError::UnregisteredScheme(scheme)) if scheme == "probe"
    ));
  }

  #[tokio::test]
  async fn uri_scheme_request_requires_scheme() {
    let app = mock_app();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
      .build()
      .unwrap();
    let request = Request::get("/example").body(Vec::new()).unwrap();
    assert!(matches!(
      get_uri_scheme_response(webview.as_ref(), request).await,
      Err(UriSchemeRequestError::MissingScheme)
    ));
  }

  #[tokio::test]
  async fn uri_scheme_request_reports_dropped_responder() {
    let app = mock_builder()
      .register_asynchronous_uri_scheme_protocol("probe", |_, _, responder| {
        tokio::spawn(async move { drop(responder) });
      })
      .build(mock_context(noop_assets()))
      .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
      .build()
      .unwrap();
    let request = Request::get("probe://localhost/example")
      .body(Vec::new())
      .unwrap();
    assert!(matches!(
      get_uri_scheme_response(webview.as_ref(), request).await,
      Err(UriSchemeRequestError::ResponderDropped)
    ));
  }

  #[cfg(desktop)]
  #[tokio::test]
  async fn uri_scheme_request_uses_the_target_webview() {
    use crate::{LogicalPosition, LogicalSize, webview::WebviewBuilder, window::WindowBuilder};

    let app = mock_builder()
      .register_uri_scheme_protocol("probe", |context, _| {
        Response::new(context.webview_label().as_bytes().to_vec())
      })
      .build(mock_context(noop_assets()))
      .unwrap();
    let window = WindowBuilder::new(&app, "parent").build().unwrap();
    let child = window
      .add_child(
        WebviewBuilder::new("child", Default::default()),
        LogicalPosition::new(0, 0),
        LogicalSize::new(100, 100),
      )
      .unwrap();
    let from_handle = WebviewWindowBuilder::new(app.handle(), "from-handle", Default::default())
      .build()
      .unwrap();
    let from_window = WebviewWindowBuilder::new(&window, "from-window", Default::default())
      .build()
      .unwrap();
    let request = Request::get("probe://localhost/example")
      .body(Vec::new())
      .unwrap();
    for webview in [&child, from_handle.as_ref(), from_window.as_ref()] {
      let response = get_uri_scheme_response(webview, request.clone())
        .await
        .unwrap();
      assert_eq!(response.body().as_ref(), webview.label().as_bytes());
    }

    let new_parent = WindowBuilder::new(&app, "new-parent").build().unwrap();
    child.reparent(&new_parent).unwrap();
    window.destroy().unwrap();
    let response = get_uri_scheme_response(&child, request.clone())
      .await
      .unwrap();
    assert_eq!(response.body().as_ref(), b"child");

    child.close().unwrap();
    assert!(matches!(
      get_uri_scheme_response(&child, request.clone()).await,
      Err(UriSchemeRequestError::WebviewClosed)
    ));
    from_window.destroy().unwrap();
    assert!(matches!(
      get_uri_scheme_response(from_window.as_ref(), request.clone()).await,
      Err(UriSchemeRequestError::WebviewClosed)
    ));

    drop(app);
    assert!(matches!(
      get_uri_scheme_response(from_handle.as_ref(), request).await,
      Err(UriSchemeRequestError::WebviewClosed)
    ));
  }

  #[test]
  fn run_app() {
    let app = mock_app();

    let w = crate::WebviewWindowBuilder::new(&app, "main", Default::default())
      .build()
      .unwrap();

    std::thread::spawn(move || {
      std::thread::sleep(Duration::from_secs(1));
      w.close().unwrap();
    });

    app.run(|_app, event| {
      println!("{event:?}");
    });
  }
}
