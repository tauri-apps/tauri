// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! The Tauri webview types and functions.

pub(crate) mod plugin;
mod webview_window;

pub use webview_window::{WebviewWindow, WebviewWindowBuilder};

/// Cookie crate used for [`Webview::set_cookie`] and [`Webview::delete_cookie`].
///
/// # Stability
///
/// This re-exported crate is still on an alpha release and might receive updates in minor Tauri releases.
pub use cookie;
use http::HeaderMap;
use serde::Serialize;
use tauri_macros::default_runtime;
pub use tauri_runtime::webview::{
  NewWindowFeatures, PageLoadEvent, PermissionKind, PermissionResponse, ScrollBarStyle,
};
// Remove this re-export in v3
pub use tauri_runtime::Cookie;
use tauri_runtime::{
  WebviewDispatch,
  webview::{DetachedWebview, InitializationScript, PendingWebview, WebviewAttributes},
};
#[cfg(desktop)]
use tauri_runtime::{
  WindowDispatch,
  dpi::{PhysicalPosition, PhysicalSize, Position, Size},
};
pub use tauri_utils::config::Color;
use tauri_utils::config::{BackgroundThrottlingPolicy, OnNewWindow, WebviewUrl, WindowConfig};
pub use url::Url;

use crate::{
  AppHandle, Emitter, Event, EventId, EventLoopMessage, EventName, Listener, Manager,
  ResourceTable, Runtime, Window,
  app::{UriSchemeResponder, WebviewEvent},
  event::{EmitArgs, EventTarget},
  ipc::{
    CallbackFn, CommandArg, CommandItem, CommandScope, GlobalScope, Invoke, InvokeBody,
    InvokeError, InvokeMessage, InvokeResolver, Origin, OwnedInvokeResponder, ScopeObject,
  },
  manager::AppManager,
  path::SafePathBuf,
  sealed::{ManagerBase, RuntimeOrDispatch},
};

use std::{
  borrow::Cow,
  hash::{Hash, Hasher},
  path::{Path, PathBuf},
  sync::{Arc, Mutex, MutexGuard},
};

pub(crate) type WebResourceRequestHandler =
  dyn Fn(http::Request<Vec<u8>>, &mut http::Response<Cow<'static, [u8]>>) + Send + Sync;
pub(crate) type NavigationHandler = dyn Fn(&Url) -> bool + Send;
pub(crate) type NewWindowHandler<R> = dyn Fn(Url, NewWindowFeatures) -> NewWindowResponse<R> + Send;
pub(crate) type UriSchemeProtocolHandler =
  Box<dyn Fn(&str, http::Request<Vec<u8>>, UriSchemeResponder) + Send + Sync>;
pub(crate) type OnPageLoad<R> = dyn Fn(Webview<R>, PageLoadPayload<'_>) + Send + Sync + 'static;
pub(crate) type OnDocumentTitleChanged<R> = dyn Fn(Webview<R>, String) + Send + 'static;
pub(crate) type DownloadHandler<R> = dyn Fn(Webview<R>, DownloadEvent<'_>) -> bool + Send + Sync;
pub(crate) type PermissionRequestHandler<R> =
  dyn Fn(Webview<R>, PermissionKind) -> PermissionResponse + Send + Sync + 'static;

#[derive(Clone, Serialize)]
pub(crate) struct CreatedEvent {
  pub(crate) label: String,
}

/// Download event for the [`WebviewBuilder#method.on_download`] hook.
#[non_exhaustive]
pub enum DownloadEvent<'a> {
  /// Download requested.
  Requested {
    /// The url being downloaded.
    url: Url,
    /// Represents where the file will be downloaded to.
    /// Can be used to set the download location by assigning a new path to it.
    /// The assigned path _must_ be absolute.
    destination: &'a mut PathBuf,
  },
  /// Download finished.
  Finished {
    /// The URL of the original download request.
    url: Url,
    /// Potentially representing the filesystem path the file was downloaded to.
    ///
    /// A value of `None` being passed instead of a `PathBuf` does not necessarily indicate that the download
    /// did not succeed, and may instead indicate some other failure - always check the third parameter if you need to
    /// know if the download succeeded.
    ///
    /// ## Platform-specific:
    ///
    /// - **macOS**: The second parameter indicating the path the file was saved to is always empty, due to API
    ///   limitations.
    path: Option<PathBuf>,
    /// Indicates if the download succeeded or not.
    success: bool,
  },
}

/// The payload for the [`WebviewBuilder::on_page_load`] hook.
#[derive(Debug, Clone)]
pub struct PageLoadPayload<'a> {
  pub(crate) url: &'a Url,
  pub(crate) event: PageLoadEvent,
}

impl<'a> PageLoadPayload<'a> {
  /// The page URL.
  pub fn url(&self) -> &'a Url {
    self.url
  }

  /// The page load event.
  pub fn event(&self) -> PageLoadEvent {
    self.event
  }
}

/// The IPC invoke request.
///
/// # Stability
///
/// This struct is **NOT** part of the public stable API and is only meant to be used
/// by internal code and external testing/fuzzing tools or custom invoke systems.
#[derive(Debug)]
pub struct InvokeRequest {
  /// The invoke command.
  pub cmd: String,
  /// The success callback.
  pub callback: CallbackFn,
  /// The error callback.
  pub error: CallbackFn,
  /// URL of the frame that requested this command.
  pub url: Url,
  /// The body of the request.
  pub body: InvokeBody,
  /// The request headers.
  pub headers: HeaderMap,
  /// The invoke key. Must match what was passed to the app manager.
  pub invoke_key: String,
}

/// The platform webview handle. Accessed with [`Webview#method.with_webview`];
#[cfg(feature = "wry")]
#[cfg_attr(docsrs, doc(cfg(feature = "wry")))]
pub struct PlatformWebview(tauri_runtime_wry::Webview);

#[cfg(feature = "wry")]
impl PlatformWebview {
  /// Returns [`webkit2gtk::WebView`] handle.
  #[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  #[cfg_attr(
    docsrs,
    doc(cfg(any(
      target_os = "linux",
      target_os = "dragonfly",
      target_os = "freebsd",
      target_os = "netbsd",
      target_os = "openbsd"
    )))
  )]
  pub fn inner(&self) -> webkit2gtk::WebView {
    self.0.clone()
  }

  /// Returns the WebView2 controller.
  #[cfg(windows)]
  #[cfg_attr(docsrs, doc(cfg(windows)))]
  pub fn controller(
    &self,
  ) -> webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller {
    self.0.controller.clone()
  }

  /// Returns the WebView2 environment.
  #[cfg(windows)]
  #[cfg_attr(docsrs, doc(cfg(windows)))]
  pub fn environment(
    &self,
  ) -> webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment {
    self.0.environment.clone()
  }

  /// Returns the [WKWebView] handle.
  ///
  /// [WKWebView]: https://developer.apple.com/documentation/webkit/wkwebview
  #[cfg(any(target_os = "macos", target_os = "ios"))]
  #[cfg_attr(docsrs, doc(cfg(any(target_os = "macos", target_os = "ios"))))]
  pub fn inner(&self) -> *mut std::ffi::c_void {
    self.0.webview
  }

  /// Returns WKWebView [controller] handle.
  ///
  /// [controller]: https://developer.apple.com/documentation/webkit/wkusercontentcontroller
  #[cfg(any(target_os = "macos", target_os = "ios"))]
  #[cfg_attr(docsrs, doc(cfg(any(target_os = "macos", target_os = "ios"))))]
  pub fn controller(&self) -> *mut std::ffi::c_void {
    self.0.manager
  }

  /// Returns [NSWindow] associated with the WKWebView webview.
  ///
  /// [NSWindow]: https://developer.apple.com/documentation/appkit/nswindow
  #[cfg(target_os = "macos")]
  #[cfg_attr(docsrs, doc(cfg(target_os = "macos")))]
  pub fn ns_window(&self) -> *mut std::ffi::c_void {
    self.0.ns_window
  }

  /// Returns [UIViewController] used by the WKWebView webview NSWindow.
  ///
  /// [UIViewController]: https://developer.apple.com/documentation/uikit/uiviewcontroller
  #[cfg(target_os = "ios")]
  #[cfg_attr(docsrs, doc(cfg(target_os = "ios")))]
  pub fn view_controller(&self) -> *mut std::ffi::c_void {
    self.0.view_controller
  }

  /// Returns handle for JNI execution.
  #[cfg(target_os = "android")]
  pub fn jni_handle(&self) -> tauri_runtime_wry::wry::JniHandle {
    self.0
  }
}

/// Response for the new window request handler.
pub enum NewWindowResponse<R: Runtime> {
  /// Allow the window to be opened with the default implementation.
  Allow,
  /// Allow the window to be opened, with the given window.
  ///
  /// ## Platform-specific:
  ///
  /// **Linux**: The webview must be related to the caller webview. See [`WebviewBuilder::with_related_view`].
  /// **Windows**: The webview must use the same environment as the caller webview. See [`WebviewBuilder::with_environment`].
  /// **macOS**: The webview must use the same webview configuration as the caller webview. See [`WebviewBuilder::with_webview_configuration`] and [`NewWindowFeatures::webview_configuration`].
  Create {
    /// Window that was created.
    window: crate::WebviewWindow<R>,
  },
  /// Deny the window from being opened.
  Deny,
}

macro_rules! unstable_struct {
    (#[doc = $doc:expr] $($tokens:tt)*) => {
      #[cfg(any(test, feature = "unstable"))]
      #[cfg_attr(docsrs, doc(cfg(feature = "unstable")))]
      #[doc = $doc]
      pub $($tokens)*

      #[cfg(not(any(test, feature = "unstable")))]
      pub(crate) $($tokens)*
    }
}

unstable_struct!(
  #[doc = "A builder for a webview."]
  struct WebviewBuilder<R: Runtime> {
    pub(crate) label: String,
    pub(crate) webview_attributes: WebviewAttributes,
    pub(crate) web_resource_request_handler: Option<Box<WebResourceRequestHandler>>,
    pub(crate) navigation_handler: Option<Box<NavigationHandler>>,
    pub(crate) on_new_window_handler: Option<OnNewWindowHandler<R>>,
    pub(crate) on_page_load_handler: Option<Box<OnPageLoad<R>>>,
    pub(crate) document_title_changed_handler: Option<Box<OnDocumentTitleChanged<R>>>,
    pub(crate) download_handler: Option<Arc<DownloadHandler<R>>>,
    pub(crate) permission_request_handler: Option<Box<PermissionRequestHandler<R>>>,
  }
);

pub(crate) enum OnNewWindowHandler<R: Runtime> {
  Fn(Box<NewWindowHandler<R>>),
  Config(#[cfg_attr(mobile, allow(dead_code))] OnNewWindow),
}

type RuntimeNewWindowHandler =
  dyn Fn(Url, NewWindowFeatures) -> tauri_runtime::webview::NewWindowResponse + Send + 'static;

/// Builds the runtime new window handler for a [`OnNewWindow`] configuration.
///
/// Returns `None` when new windows are denied, which is also the runtime default.
#[cfg(desktop)]
fn config_new_window_handler<R: Runtime>(
  app_handle: AppHandle<R>,
  webview_label: &str,
  on_new_window: OnNewWindow,
) -> Option<Box<RuntimeNewWindowHandler>> {
  use tauri_runtime::webview::NewWindowResponse as Response;

  let (create_tauri_window, urls) = match on_new_window {
    OnNewWindow::AllowDefault { urls } => (false, urls),
    OnNewWindow::AllowTauriWindow { urls } => (true, urls),
    _ => return None,
  };

  let webview_label = webview_label.to_string();

  let urls = urls.map(Arc::new);

  Some(Box::new(move |url: Url, features| {
    let mut created_window_count = 0;
    let allowed = urls
      .as_ref()
      .is_none_or(|urls| urls.iter().any(|pattern| pattern.test(&url)));
    if !allowed {
      return Response::Deny;
    }
    if !create_tauri_window {
      return Response::Allow;
    }

    let label = loop {
      let label = format!("{webview_label}-created-{created_window_count}");
      created_window_count += 1;
      if app_handle.manager.get_webview(&label).is_none()
        && app_handle.manager.get_window(&label).is_none()
      {
        break label;
      }
    };

    let mut builder = WebviewWindowBuilder::new(
      &app_handle,
      label,
      WebviewUrl::External("about:blank".parse().expect("about:blank is a valid URL")),
    )
    .window_features(features)
    .on_document_title_changed(|window, title| {
      if let Err(e) = window.set_title(&title) {
        log::error!("failed to set window title: {e}");
      }
    })
    .title(url.as_str());

    // the scope must also apply to navigations inside the created window,
    // otherwise the opener could redirect it to any URL after it is created
    if let Some(urls) = &urls {
      builder = builder.on_navigation(created_window_navigation_handler(urls.clone()));
    }

    match builder.build() {
      Ok(window) => Response::Create {
        window_id: window.window.window.id,
      },
      Err(e) => {
        log::error!("failed to create window for new window request: {e}");
        Response::Deny
      }
    }
  }))
}

/// Navigation handler for windows created by [`OnNewWindow::AllowTauriWindow`] when `urls` is set.
///
/// `about:blank` is always allowed since it is the initial URL of the created window.
#[cfg(desktop)]
fn created_window_navigation_handler(
  urls: Arc<Vec<tauri_utils::url::UrlScope>>,
) -> impl Fn(&Url) -> bool + Send + 'static {
  move |url| url.as_str() == "about:blank" || urls.iter().any(|pattern| pattern.test(url))
}

#[cfg_attr(not(feature = "unstable"), allow(dead_code))]
impl<R: Runtime> WebviewBuilder<R> {
  /// Initializes a webview builder with the given webview label and URL to load.
  ///
  /// # Known issues
  ///
  /// On Windows, this function deadlocks when used in a synchronous command or event handlers, see [the Webview2 issue].
  /// You should use `async` commands and separate threads when creating webviews.
  ///
  /// # Platform-specific
  ///
  /// - **Android / iOS:** Unsupported.
  ///
  /// # Examples
  ///
  /// - Create a webview in the setup hook:
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```
tauri::Builder::default()
  .setup(|app| {
    let window = tauri::window::WindowBuilder::new(app, "label").build()?;
    let webview_builder = tauri::webview::WebviewBuilder::new("label", tauri::WebviewUrl::App("index.html".into()));
    let webview = window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap());
    Ok(())
  });
```
  "####
  )]
  ///
  /// - Create a webview in a separate thread:
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```
tauri::Builder::default()
  .setup(|app| {
    let handle = app.handle().clone();
    std::thread::spawn(move || {
      let window = tauri::window::WindowBuilder::new(&handle, "label").build().unwrap();
      let webview_builder = tauri::webview::WebviewBuilder::new("label", tauri::WebviewUrl::App("index.html".into()));
      window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap());
    });
    Ok(())
  });
```
   "####
  )]
  ///
  /// - Create a webview in a command:
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```
#[tauri::command]
async fn create_window(app: tauri::AppHandle) {
  let window = tauri::window::WindowBuilder::new(&app, "label").build().unwrap();
  let webview_builder = tauri::webview::WebviewBuilder::new("label", tauri::WebviewUrl::External("https://tauri.app/".parse().unwrap()));
  window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap());
}
```
  "####
  )]
  ///
  /// [the Webview2 issue]: https://github.com/tauri-apps/wry/issues/583
  pub fn new<L: Into<String>>(label: L, url: WebviewUrl) -> Self {
    Self {
      label: label.into(),
      webview_attributes: WebviewAttributes::new(url),
      web_resource_request_handler: None,
      navigation_handler: None,
      on_new_window_handler: None,
      on_page_load_handler: None,
      document_title_changed_handler: None,
      download_handler: None,
      permission_request_handler: None,
    }
  }

  /// Initializes a webview builder from a [`WindowConfig`] from tauri.conf.json.
  /// Keep in mind that you can't create 2 webviews with the same `label` so make sure
  /// that the initial webview was closed or change the label of the new [`WebviewBuilder`].
  ///
  /// New window requests are handled according to [`WindowConfig::on_new_window`].
  /// Note that windows created by [`OnNewWindow::AllowTauriWindow`] are labeled `{label}-created-{n}`,
  /// so capabilities matching them with a glob (such as `*` or `{label}*`) also apply to them.
  /// See [`OnNewWindow::AllowTauriWindow`] for more information.
  ///
  /// # Known issues
  ///
  /// On Windows, this function deadlocks when used in a synchronous command or event handlers, see [the Webview2 issue].
  /// You should use `async` commands and separate threads when creating webviews.
  ///
  /// # Platform-specific
  ///
  /// - **Android / iOS:** Unsupported.
  ///
  /// # Examples
  ///
  /// - Create a webview in a command:
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```
#[tauri::command]
async fn create_window(app: tauri::AppHandle) {
  let window = tauri::window::WindowBuilder::new(&app, "label").build().unwrap();
  let webview_builder = tauri::webview::WebviewBuilder::from_config(&app.config().app.windows.get(0).unwrap().clone());
  window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap());
}
```
  "####
  )]
  ///
  /// [the Webview2 issue]: https://github.com/tauri-apps/wry/issues/583
  pub fn from_config(config: &WindowConfig) -> Self {
    let mut config = config.to_owned();

    if let Some(data_directory) = &config.data_directory {
      let local_dir = dirs::data_local_dir();
      if local_dir.is_none() {
        #[cfg(feature = "tracing")]
        tracing::error!("failed to resolve data directory");
      }
      let resolve_data_dir_res = local_dir
        .and_then(|local_dir| {
          SafePathBuf::new(data_directory.clone())
            .inspect_err(|_err| {
              #[cfg(feature = "tracing")]
              tracing::error!(
                "data_directory `{}` is not a safe path, ignoring config. Validation error was: {_err}",
                data_directory.display()
              );
            })
            .map(|p| (local_dir, p))
            .ok()
        })
        .and_then(|(local_dir, data_directory)| {
          if data_directory.as_ref().is_relative() {
            Some(local_dir.join(&config.label).join(data_directory.as_ref()))
            } else {
              #[cfg(feature = "tracing")]
              tracing::error!(
                "data_directory `{}` is not a relative path, ignoring config.",
                data_directory.display()
              );
              None
            }
        });
      config.data_directory = resolve_data_dir_res;
    }

    Self {
      label: config.label.clone(),
      webview_attributes: WebviewAttributes::from(&config),
      web_resource_request_handler: None,
      navigation_handler: None,
      on_new_window_handler: Some(OnNewWindowHandler::Config(config.on_new_window)),
      on_page_load_handler: None,
      document_title_changed_handler: None,
      download_handler: None,
      permission_request_handler: None,
    }
  }

  /// Defines a closure to be executed when the webview makes an HTTP request for a web resource, allowing you to modify the response.
  ///
  /// Currently only implemented for the `tauri` URI protocol.
  ///
  /// **NOTE:** Currently this is **not** executed when using external URLs such as a development server,
  /// but it might be implemented in the future. **Always** check the request URL.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::{
  utils::config::{Csp, CspDirectiveSources, WebviewUrl},
  window::WindowBuilder,
  webview::WebviewBuilder,
};
use http::header::HeaderValue;
use std::collections::HashMap;
tauri::Builder::default()
  .setup(|app| {
    let window = tauri::window::WindowBuilder::new(app, "label").build()?;

    let webview_builder = WebviewBuilder::new("core", WebviewUrl::App("index.html".into()))
      .on_web_resource_request(|request, response| {
        if request.uri().scheme_str() == Some("tauri") {
          // if we have a CSP header, Tauri is loading an HTML file
          //  for this example, let's dynamically change the CSP
          if let Some(csp) = response.headers_mut().get_mut("Content-Security-Policy") {
            // use the tauri helper to parse the CSP policy to a map
            let mut csp_map: HashMap<String, CspDirectiveSources> = Csp::Policy(csp.to_str().unwrap().to_string()).into();
            csp_map.entry("script-src".to_string()).or_insert_with(Default::default).push("'unsafe-inline'");
            // use the tauri helper to get a CSP string from the map
            let csp_string = Csp::from(csp_map).to_string();
            *csp = HeaderValue::from_str(&csp_string).unwrap();
          }
        }
      });

    let webview = window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap())?;

    Ok(())
  });
```
  "####
  )]
  pub fn on_web_resource_request<
    F: Fn(http::Request<Vec<u8>>, &mut http::Response<Cow<'static, [u8]>>) + Send + Sync + 'static,
  >(
    mut self,
    f: F,
  ) -> Self {
    self.web_resource_request_handler.replace(Box::new(f));
    self
  }

  /// Defines a closure to be executed when the webview navigates to a URL. Returning `false` cancels the navigation.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::{
  utils::config::{Csp, CspDirectiveSources, WebviewUrl},
  window::WindowBuilder,
  webview::WebviewBuilder,
};
use http::header::HeaderValue;
use std::collections::HashMap;
tauri::Builder::default()
  .setup(|app| {
    let window = tauri::window::WindowBuilder::new(app, "label").build()?;

    let webview_builder = WebviewBuilder::new("core", WebviewUrl::App("index.html".into()))
      .on_navigation(|url| {
        // allow the production URL or localhost on dev
        url.scheme() == "tauri" || (cfg!(dev) && url.host_str() == Some("localhost"))
      });

    let webview = window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap())?;
    Ok(())
  });
```
  "####
  )]
  pub fn on_navigation<F: Fn(&Url) -> bool + Send + 'static>(mut self, f: F) -> Self {
    self.navigation_handler.replace(Box::new(f));
    self
  }

  /// Set a new window request handler to decide if incoming url is allowed to be opened.
  ///
  /// A new window is requested to be opened by the [window.open] API.
  ///
  /// The closure take the URL to open and the window features object and returns [`NewWindowResponse`] to determine whether the window should open.
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::{
  utils::config::{Csp, CspDirectiveSources, WebviewUrl},
  window::WindowBuilder,
  webview::WebviewBuilder,
};
use http::header::HeaderValue;
use std::collections::HashMap;
tauri::Builder::default()
  .setup(|app| {
    let window = tauri::window::WindowBuilder::new(app, "label").build()?;

    let app_ = app.handle().clone();
    let webview_builder = WebviewBuilder::new("core", WebviewUrl::App("index.html".into()))
      .on_new_window(move |url, features| {
        let builder = tauri::WebviewWindowBuilder::new(
          &app_,
          // note: add an ID counter or random label generator to support multiple opened windows at the same time
          "opened-window",
          tauri::WebviewUrl::External("about:blank".parse().unwrap()),
        )
        .window_features(features)
        .on_document_title_changed(|window, title| {
          window.set_title(&title).unwrap();
        })
        .title(url.as_str());

        let window = builder.build().unwrap();
        tauri::webview::NewWindowResponse::Create { window }
      });

    let webview = window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap())?;
    Ok(())
  });
```
  "####
  )]
  ///
  /// # Platform-specific
  ///
  /// - **Android / iOS**: Not supported.
  ///
  /// [window.open]: https://developer.mozilla.org/en-US/docs/Web/API/Window/open
  pub fn on_new_window<F: Fn(Url, NewWindowFeatures) -> NewWindowResponse<R> + Send + 'static>(
    mut self,
    f: F,
  ) -> Self {
    self
      .on_new_window_handler
      .replace(OnNewWindowHandler::Fn(Box::new(f)));
    self
  }

  /// Defines a closure to be executed when document title change.
  pub fn on_document_title_changed<F: Fn(Webview<R>, String) + Send + 'static>(
    mut self,
    f: F,
  ) -> Self {
    self.document_title_changed_handler.replace(Box::new(f));
    self
  }

  /// Set a download event handler to be notified when a download is requested or finished.
  ///
  /// Returning `false` prevents the download from happening on a [`DownloadEvent::Requested`] event.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::{
  utils::config::{Csp, CspDirectiveSources, WebviewUrl},
  window::WindowBuilder,
  webview::{DownloadEvent, WebviewBuilder},
};

tauri::Builder::default()
  .setup(|app| {
    let window = WindowBuilder::new(app, "label").build()?;
    let webview_builder = WebviewBuilder::new("core", WebviewUrl::App("index.html".into()))
      .on_download(|webview, event| {
        match event {
          DownloadEvent::Requested { url, destination } => {
            println!("downloading {}", url);
            *destination = "/home/tauri/target/path".into();
          }
          DownloadEvent::Finished { url, path, success } => {
            println!("downloaded {} to {:?}, success: {}", url, path, success);
          }
          _ => (),
        }
        // let the download start
        true
      });

    let webview = window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap())?;
    Ok(())
  });
```
  "####
  )]
  pub fn on_download<F: Fn(Webview<R>, DownloadEvent<'_>) -> bool + Send + Sync + 'static>(
    mut self,
    f: F,
  ) -> Self {
    self.download_handler.replace(Arc::new(f));
    self
  }

  /// Defines a closure to be executed when a page load event is triggered.
  /// The event can be either [`PageLoadEvent::Started`] if the page has started loading
  /// or [`PageLoadEvent::Finished`] when the page finishes loading.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::{
  utils::config::{Csp, CspDirectiveSources, WebviewUrl},
  window::WindowBuilder,
  webview::{PageLoadEvent, WebviewBuilder},
};
use http::header::HeaderValue;
use std::collections::HashMap;
tauri::Builder::default()
  .setup(|app| {
    let window = tauri::window::WindowBuilder::new(app, "label").build()?;
    let webview_builder = WebviewBuilder::new("core", WebviewUrl::App("index.html".into()))
      .on_page_load(|webview, payload| {
        match payload.event() {
          PageLoadEvent::Started => {
            println!("{} finished loading", payload.url());
          }
          PageLoadEvent::Finished => {
            println!("{} finished loading", payload.url());
          }
        }
      });
    let webview = window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap())?;
    Ok(())
  });
```
  "####
  )]
  pub fn on_page_load<F: Fn(Webview<R>, PageLoadPayload<'_>) + Send + Sync + 'static>(
    mut self,
    f: F,
  ) -> Self {
    self.on_page_load_handler.replace(Box::new(f));
    self
  }

  /// Defines a closure to be executed when a permission is requested.
  ///
  /// The handler receives the [`PermissionKind`] and should return
  /// the desired [`PermissionResponse`].
  ///
  /// This is called before [`crate::Builder::on_permission_request`],
  /// and skips it if the returned response is not [`crate::webview::PermissionResponse::Default`].
  ///
  /// > [!NOTE]
  /// > This handler only triggers for new permission requests. If the user has already
  /// > allowed or denied a permission persistently within the webview, the browser
  /// > will use the saved preference instead of calling this handler.
  ///
  /// ## Platform-specific:
  ///
  /// - **Windows**: Fully supported via WebView2's PermissionRequested event.
  /// - **macOS / iOS**: Fully supported via WKUIDelegate's requestMediaCapturePermission.
  /// - **Linux**: Fully supported via WebKitGTK's permission-request signal.
  /// - **Android**: Supported via JNI bridge for geolocation, microphone, camera,
  ///   protected media, and MIDI requests. Android runtime permissions may still
  ///   trigger native OS prompts before access is granted.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::webview::{WebviewBuilder, PermissionKind, PermissionResponse};
tauri::Builder::default()
  .setup(|app| {
    let window = tauri::window::WindowBuilder::new(app, "label").build()?;
    let webview_builder = WebviewBuilder::new("core", tauri::WebviewUrl::App("index.html".into()))
      .on_permission_request(|webview, kind| {
        match kind {
          PermissionKind::Geolocation => PermissionResponse::Allow,
          PermissionKind::Notifications => PermissionResponse::Allow,
          _ => PermissionResponse::Default,
        }
      });
    let webview = window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap())?;
    Ok(())
  });
```
  "####
  )]
  pub fn on_permission_request<
    F: Fn(Webview<R>, PermissionKind) -> PermissionResponse + Send + Sync + 'static,
  >(
    mut self,
    f: F,
  ) -> Self {
    self.permission_request_handler.replace(Box::new(f));
    self
  }

  pub(crate) fn into_pending_webview<M: Manager<R>>(
    mut self,
    manager: &M,
    window_label: &str,
  ) -> crate::Result<PendingWebview<EventLoopMessage, R>> {
    let mut pending = PendingWebview::new(self.webview_attributes, self.label.clone())?;
    pending.navigation_handler = self.navigation_handler.take();
    pending.new_window_handler = match self.on_new_window_handler.take() {
      Some(OnNewWindowHandler::Fn(handler)) => Some(Box::new(
        move |url, features: NewWindowFeatures| match handler(url, features) {
          NewWindowResponse::Allow => tauri_runtime::webview::NewWindowResponse::Allow,
          #[cfg(mobile)]
          NewWindowResponse::Create { window: _ } => {
            tauri_runtime::webview::NewWindowResponse::Allow
          }
          #[cfg(desktop)]
          NewWindowResponse::Create { window } => {
            tauri_runtime::webview::NewWindowResponse::Create {
              window_id: window.window.window.id,
            }
          }
          NewWindowResponse::Deny => tauri_runtime::webview::NewWindowResponse::Deny,
        },
      ) as Box<RuntimeNewWindowHandler>),
      #[cfg(desktop)]
      Some(OnNewWindowHandler::Config(on_new_window)) => {
        config_new_window_handler(manager.app_handle().clone(), &self.label, on_new_window)
      }
      // new window requests are not supported on mobile
      #[cfg(mobile)]
      Some(OnNewWindowHandler::Config(_)) => None,
      None => None,
    };

    if let Some(document_title_changed_handler) = self.document_title_changed_handler.take() {
      let label = pending.label.clone();
      let manager = manager.manager_owned();
      pending
        .document_title_changed_handler
        .replace(Box::new(move |title| {
          if let Some(w) = manager.get_webview(&label) {
            document_title_changed_handler(w, title);
          }
        }));
    }
    pending.web_resource_request_handler = self.web_resource_request_handler.take();

    if let Some(download_handler) = self.download_handler.take() {
      let label = pending.label.clone();
      let manager = manager.manager_owned();
      pending.download_handler.replace(Arc::new(move |event| {
        if let Some(w) = manager.get_webview(&label) {
          download_handler(
            w,
            match event {
              tauri_runtime::webview::DownloadEvent::Requested { url, destination } => {
                DownloadEvent::Requested { url, destination }
              }
              tauri_runtime::webview::DownloadEvent::Finished { url, path, success } => {
                DownloadEvent::Finished { url, path, success }
              }
            },
          )
        } else {
          false
        }
      }));
    }

    let label_ = pending.label.clone();
    let manager_ = manager.manager_owned();
    pending
      .on_page_load_handler
      .replace(Box::new(move |url, event| {
        if let Some(w) = manager_.get_webview(&label_) {
          if let Some(handler) = self.on_page_load_handler.as_ref() {
            handler(w, PageLoadPayload { url: &url, event });
          }
        }
      }));

    let label_ = pending.label.clone();
    let manager_ = manager.manager_owned();
    if let Some(handler) = self.permission_request_handler {
      pending.permission_request_handler = Some(Box::new(move |kind| {
        if let Some(w) = manager_.get_webview(&label_) {
          handler(w, kind)
        } else {
          PermissionResponse::Default
        }
      }));
    }

    manager
      .manager()
      .webview
      .prepare_webview(manager, pending, window_label)
  }

  /// Creates a new webview on the given window.
  #[cfg(desktop)]
  pub(crate) fn build(
    self,
    window: Window<R>,
    position: Position,
    size: Size,
  ) -> crate::Result<Webview<R>> {
    let app_manager = window.manager();

    let mut pending = self.into_pending_webview(&window, window.label())?;

    pending.webview_attributes.bounds = Some(tauri_runtime::dpi::Rect { size, position });

    let use_https_scheme = pending.webview_attributes.use_https_scheme;

    let webview = match &mut window.runtime() {
      RuntimeOrDispatch::Dispatch(dispatcher) => dispatcher.create_webview(pending),
      _ => unimplemented!(),
    }
    .map(|webview| {
      app_manager
        .webview
        .attach_webview(window.clone(), webview, use_https_scheme)
    })?;

    Ok(webview)
  }
}

/// Webview attributes.
impl<R: Runtime> WebviewBuilder<R> {
  /// Sets whether clicking an inactive window also clicks through to the webview.
  #[must_use]
  pub fn accept_first_mouse(mut self, accept: bool) -> Self {
    self.webview_attributes.accept_first_mouse = accept;
    self
  }

  /// Adds the provided JavaScript to a list of scripts that should be run after the global object has been created,
  /// but before the HTML document has been parsed and before any other script included by the HTML document is run.
  ///
  /// Since it runs on all top-level document navigations,
  /// it's recommended to check the `window.location` to guard your script from running on unexpected origins.
  ///
  /// This is executed only on the main frame.
  /// If you only want to run it in all frames, use [`Self::initialization_script_for_all_frames`] instead.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows:** scripts are always added to subframes.
  /// - **Android:** When [addDocumentStartJavaScript] is not supported,
  ///   we prepend initialization scripts to each HTML head (implementation only supported on custom protocol URLs).
  ///   For remote URLs, we use [onPageStarted] which is not guaranteed to run before other scripts.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust
use tauri::{WindowBuilder, Runtime};

const INIT_SCRIPT: &str = r#"
  if (window.location.origin === 'https://tauri.app') {
    console.log("hello world from js init script");

    window.__MY_CUSTOM_PROPERTY__ = { foo: 'bar' };
  }
"#;

fn main() {
  tauri::Builder::default()
    .setup(|app| {
      let window = tauri::window::WindowBuilder::new(app, "label").build()?;
      let webview_builder = tauri::webview::WebviewBuilder::new("label", tauri::WebviewUrl::App("index.html".into()))
        .initialization_script(INIT_SCRIPT);
      let webview = window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap())?;
      Ok(())
    });
}
```
  "####
  )]
  ///
  /// [addDocumentStartJavaScript]: https://developer.android.com/reference/androidx/webkit/WebViewCompat#addDocumentStartJavaScript(android.webkit.WebView,java.lang.String,java.util.Set%3Cjava.lang.String%3E)
  /// [onPageStarted]: https://developer.android.com/reference/android/webkit/WebViewClient#onPageStarted(android.webkit.WebView,%20java.lang.String,%20android.graphics.Bitmap)
  #[must_use]
  pub fn initialization_script(mut self, script: impl Into<String>) -> Self {
    self
      .webview_attributes
      .initialization_scripts
      .push(InitializationScript {
        script: script.into(),
        for_main_frame_only: true,
      });
    self
  }

  /// Adds the provided JavaScript to a list of scripts that should be run after the global object has been created,
  /// but before the HTML document has been parsed and before any other script included by the HTML document is run.
  ///
  /// Since it runs on all top-level document navigations and also child frame page navigations,
  /// it's recommended to check the `window.location` to guard your script from running on unexpected origins.
  ///
  /// This is executed on all frames (main frame and also sub frames).
  /// If you only want to run the script in the main frame, use [`Self::initialization_script`] instead.
  ///
  /// ## Platform-specific
  ///
  /// - **Android:** When [addDocumentStartJavaScript] is not supported,
  ///   we prepend initialization scripts to each HTML head (implementation only supported on custom protocol URLs).
  ///   For remote URLs, we use [onPageStarted] which is not guaranteed to run before other scripts.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust
use tauri::{WindowBuilder, Runtime};

const INIT_SCRIPT: &str = r#"
  if (window.location.origin === 'https://tauri.app') {
    console.log("hello world from js init script");

    window.__MY_CUSTOM_PROPERTY__ = { foo: 'bar' };
  }
"#;

fn main() {
  tauri::Builder::default()
    .setup(|app| {
      let window = tauri::window::WindowBuilder::new(app, "label").build()?;
      let webview_builder = tauri::webview::WebviewBuilder::new("label", tauri::WebviewUrl::App("index.html".into()))
        .initialization_script_for_all_frames(INIT_SCRIPT);
      let webview = window.add_child(webview_builder, tauri::LogicalPosition::new(0, 0), window.inner_size().unwrap())?;
      Ok(())
    });
}
```
  "####
  )]
  ///
  /// [addDocumentStartJavaScript]: https://developer.android.com/reference/androidx/webkit/WebViewCompat#addDocumentStartJavaScript(android.webkit.WebView,java.lang.String,java.util.Set%3Cjava.lang.String%3E)
  /// [onPageStarted]: https://developer.android.com/reference/android/webkit/WebViewClient#onPageStarted(android.webkit.WebView,%20java.lang.String,%20android.graphics.Bitmap)
  #[must_use]
  pub fn initialization_script_for_all_frames(mut self, script: impl Into<String>) -> Self {
    self
      .webview_attributes
      .initialization_scripts
      .push(InitializationScript {
        script: script.into(),
        for_main_frame_only: false,
      });
    self
  }

  /// Set the user agent for the webview
  #[must_use]
  pub fn user_agent(mut self, user_agent: &str) -> Self {
    self.webview_attributes.user_agent = Some(user_agent.to_string());
    self
  }

  /// Set additional arguments for the webview.
  ///
  /// ## Platform-specific
  ///
  /// - **macOS / Linux / Android / iOS**: Unsupported.
  ///
  /// ## Warning
  ///
  /// Webview instances with different browser arguments must also have different [data directories](Self::data_directory).
  ///
  /// By default wry passes `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection`
  /// so if you use this method, you also need to disable these components by yourself if you want.
  ///
  /// Setting this prevents wry from automatically adding the proxy argument for
  /// [`proxy_url`](Self::proxy_url); include `--proxy-server=<url>` in the arguments if you need a proxy.
  #[must_use]
  pub fn additional_browser_args(mut self, additional_args: &str) -> Self {
    self.webview_attributes.additional_browser_args = Some(additional_args.to_string());
    self
  }

  /// Data directory for the webview.
  #[must_use]
  pub fn data_directory(mut self, data_directory: PathBuf) -> Self {
    self
      .webview_attributes
      .data_directory
      .replace(data_directory);
    self
  }

  /// Disables the drag and drop handler used internally to generate [`DragDropEvent`](crate::DragDropEvent)s.
  ///
  /// This is required to use HTML5 drag and drop APIs on the frontend on Windows since we replace the drag drop handler of WebView2.
  #[must_use]
  pub fn disable_drag_drop_handler(mut self) -> Self {
    self.webview_attributes.drag_drop_handler_enabled = false;
    self
  }

  /// Enables clipboard access for the page rendered on **Linux** and **Windows**.
  ///
  /// ## Platform-specific
  ///
  /// - **Linux**: The page can copy, cut and paste with `document.execCommand()` without a user
  ///   gesture, and read the clipboard with `navigator.clipboard` in response to one. By default, it
  ///   can only copy and cut, and only in response to a user gesture.
  /// - **Windows**: The page can read the clipboard with `navigator.clipboard.read()` and
  ///   `navigator.clipboard.readText()` without WebView2's permission prompt. `document.execCommand()`
  ///   isn't affected. To decide in code instead, answer
  ///   [`PermissionKind::ClipboardRead`] in [`Self::on_permission_request`].
  /// - **macOS**: Has no effect. The page always needs a user gesture to access the clipboard, and
  ///   the user may have to confirm a paste. To use the clipboard shortcuts, you still need to add
  ///   menu item accelerators.
  #[must_use]
  pub fn enable_clipboard_access(mut self) -> Self {
    self.webview_attributes.clipboard = true;
    self
  }

  /// Enable or disable incognito mode for the WebView.
  ///
  ///  ## Platform-specific:
  ///
  ///  - **Windows**: Requires WebView2 Runtime version 101.0.1210.39 or higher, does nothing on older versions,
  ///    see https://learn.microsoft.com/en-us/microsoft-edge/webview2/release-notes/archive?tabs=dotnetcsharp#10121039
  ///  - **Android**: Unsupported.
  ///  - **macOS / iOS**: Uses the nonPersistent DataStore
  #[must_use]
  pub fn incognito(mut self, incognito: bool) -> Self {
    self.webview_attributes.incognito = incognito;
    self
  }

  /// Set a proxy URL for the WebView for all network requests.
  ///
  /// Must be either a `http://` or a `socks5://` URL.
  ///
  /// ## Platform-specific
  ///
  /// - **macOS**: Requires the `macos-proxy` feature flag and only compiles for macOS 14+.
  /// - **Windows**:
  ///   - Implemented via the `--proxy-server` browser argument; webview instances with different
  ///     proxy URLs must also have different [data directories](Self::data_directory).
  ///   - Ignored if [`additional_browser_args`](Self::additional_browser_args) is also set;
  ///     include `--proxy-server=<url>` in `additional_browser_args` instead.
  #[must_use]
  pub fn proxy_url(mut self, url: Url) -> Self {
    self.webview_attributes.proxy_url = Some(url);
    self
  }

  /// Enable or disable transparency for the WebView.
  #[must_use]
  pub fn transparent(mut self, transparent: bool) -> Self {
    self.webview_attributes.transparent = transparent;
    self
  }

  /// Whether the webview should be focused or not.
  #[must_use]
  pub fn focused(mut self, focus: bool) -> Self {
    self.webview_attributes.focus = focus;
    self
  }

  /// Sets the webview to automatically grow and shrink its size and position when the parent window resizes.
  #[must_use]
  pub fn auto_resize(mut self) -> Self {
    self.webview_attributes.auto_resize = true;
    self
  }

  /// Whether page zooming by hotkeys and mousewheel should be enabled or not.
  ///
  /// ## Platform-specific:
  ///
  /// - **Windows**: Controls WebView2's [`IsZoomControlEnabled`](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/winrt/microsoft_web_webview2_core/corewebview2settings?view=webview2-winrt-1.0.2420.47#iszoomcontrolenabled) setting.
  /// - **MacOS / Linux**: Injects a polyfill that zooms in and out with `Ctrl/Cmd + [- = +]` hotkeys or mousewheel events,
  ///   20% in each step, ranging from 20% to 1000%. Requires `core:webview:allow-set-webview-zoom` permission
  ///
  /// - **Android / iOS**: Unsupported.
  #[must_use]
  pub fn zoom_hotkeys_enabled(mut self, enabled: bool) -> Self {
    self.webview_attributes.zoom_hotkeys_enabled = enabled;
    self
  }

  /// Whether browser extensions can be installed for the webview process
  ///
  /// ## Platform-specific:
  ///
  /// - **Windows**: Enables the WebView2 environment's [`AreBrowserExtensionsEnabled`](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/winrt/microsoft_web_webview2_core/corewebview2environmentoptions?view=webview2-winrt-1.0.2739.15#arebrowserextensionsenabled)
  /// - **MacOS / Linux / iOS / Android** - Unsupported.
  #[must_use]
  pub fn browser_extensions_enabled(mut self, enabled: bool) -> Self {
    self.webview_attributes.browser_extensions_enabled = enabled;
    self
  }

  /// Whether browser keyboard shortcuts (such as F5, Ctrl+R, Ctrl+F, Ctrl+P) are enabled.
  ///
  /// Defaults to `true`.
  ///
  /// ## Platform-specific:
  ///
  /// - **Windows**: Maps to [`ICoreWebView2Settings3::AreBrowserAcceleratorKeysEnabled`](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/winrt/microsoft_web_webview2_core/corewebview2settings#arebrowseracceleratorkeysenabled).
  /// - **Linux / macOS / Android / iOS**: Unsupported.
  #[must_use]
  pub fn browser_accelerator_keys(mut self, enabled: bool) -> Self {
    self.webview_attributes.browser_accelerator_keys = enabled;
    self
  }

  /// Set the path from which to load extensions from. Extensions stored in this path should be unpacked Chrome extensions on Windows, and compiled `.so` extensions on Linux.
  ///
  /// ## Platform-specific:
  ///
  /// - **Windows**: Browser extensions must first be enabled. See [`browser_extensions_enabled`](Self::browser_extensions_enabled)
  /// - **MacOS / iOS / Android** - Unsupported.
  #[must_use]
  pub fn extensions_path(mut self, path: impl AsRef<Path>) -> Self {
    self.webview_attributes.extensions_path = Some(path.as_ref().to_path_buf());
    self
  }

  /// Initialize the WebView with a custom data store identifier.
  /// Can be used as a replacement for data_directory not being available in WKWebView.
  ///
  /// - **macOS / iOS**: Available on macOS >= 14 and iOS >= 17
  /// - **Windows / Linux / Android**: Unsupported.
  ///
  /// Note: Enable incognito mode to use the `nonPersistent` DataStore.
  #[must_use]
  #[deprecated(
    since = "2.13.0",
    note = "Use `profile_identifier` instead, which is also supported on Windows."
  )]
  pub fn data_store_identifier(mut self, data_store_identifier: [u8; 16]) -> Self {
    self.webview_attributes.data_store_identifier = Some(data_store_identifier);
    self
  }

  /// Isolates the webview's browsing data (cookies, local storage, IndexedDB, cache, etc.)
  /// in a profile identified by the given 16 bytes, usually a UUID.
  ///
  /// Webviews using the same identifier share their browsing data,
  /// while webviews using different identifiers are fully isolated from each other.
  ///
  /// ## Platform-specific
  ///
  /// - **macOS / iOS**: Uses a [`WKWebsiteDataStore`] created with this identifier.
  ///   Available on macOS >= 14 and iOS >= 17. Enable [incognito](Self::incognito) to use a
  ///   non-persistent data store instead.
  /// - **Windows**: Uses a [WebView2 profile] named after the lowercase hex representation of the identifier,
  ///   stored inside the [data directory](Self::data_directory), so webviews sharing a data directory
  ///   still share a single browser process. Requires WebView2 Runtime 101+, older runtimes ignore this setting.
  /// - **Linux / Android**: Unsupported.
  ///
  /// Use `AppHandle::fetch_profile_identifiers` and `AppHandle::remove_profile` to manage the profiles.
  ///
  /// [`WKWebsiteDataStore`]: https://developer.apple.com/documentation/webkit/wkwebsitedatastore/init(foridentifier:)
  /// [WebView2 profile]: https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/multi-profile-support
  #[must_use]
  pub fn profile_identifier(mut self, profile_identifier: [u8; 16]) -> Self {
    self.webview_attributes.profile_identifier = Some(profile_identifier);
    self
  }

  /// Sets whether the custom protocols should use `https://<scheme>.localhost` instead of the default `http://<scheme>.localhost` on Windows and Android. Defaults to `false`.
  ///
  /// ## Note
  ///
  /// Using a `https` scheme will NOT allow mixed content when trying to fetch `http` endpoints and therefore will not match the behavior of the `<scheme>://localhost` protocols used on macOS and Linux.
  ///
  /// ## Warning
  ///
  /// Changing this value between releases will change the IndexedDB, cookies and localstorage location and your app will not be able to access the old data.
  ///
  /// ## Platform-specific
  ///
  /// - **Android**: When `app > androidTauriProtocolHostname` is set, the app itself is always served from
  ///   `https://<androidTauriProtocolHostname>`; this setting only applies to the other custom protocols.
  #[must_use]
  pub fn use_https_scheme(mut self, enabled: bool) -> Self {
    self.webview_attributes.use_https_scheme = enabled;
    self
  }

  /// Whether web inspector, which is usually called browser devtools, is enabled or not. Enabled by default.
  ///
  /// This API works in **debug** builds, but requires `devtools` feature flag to enable it in **release** builds.
  ///
  /// ## Platform-specific
  ///
  /// - macOS: This will call private functions on **macOS**
  /// - Android: Open `chrome://inspect/#devices` in Chrome to get the devtools window. Wry's `WebView` devtools API isn't supported on Android.
  /// - iOS: Open Safari > Develop > [Your Device Name] > [Your WebView] to get the devtools window.
  #[must_use]
  pub fn devtools(mut self, enabled: bool) -> Self {
    self.webview_attributes.devtools.replace(enabled);
    self
  }

  /// Set the webview background color.
  ///
  /// ## Platform-specific:
  ///
  /// - **macOS / iOS**: Not implemented.
  /// - **Windows**: On Windows 7, alpha channel is ignored.
  /// - **Windows**: On Windows 8 and newer, if alpha channel is not `0`, it will be ignored.
  #[must_use]
  pub fn background_color(mut self, color: Color) -> Self {
    self.webview_attributes.background_color = Some(color);
    self
  }

  /// Change the default background throttling behaviour.
  ///
  /// By default, browsers use a suspend policy that will throttle timers and even unload
  /// the whole tab (view) to free resources after roughly 5 minutes when a view became
  /// minimized or hidden. This will pause all tasks until the documents visibility state
  /// changes back from hidden to visible by bringing the view back to the foreground.
  ///
  /// ## Platform-specific
  ///
  /// - **Linux / Windows / Android**: Unsupported. Workarounds like a pending WebLock transaction might suffice.
  /// - **iOS**: Supported since version 17.0+.
  /// - **macOS**: Supported since version 14.0+.
  ///
  /// see <https://github.com/tauri-apps/tauri/issues/5250#issuecomment-2569380578>
  #[must_use]
  pub fn background_throttling(mut self, policy: BackgroundThrottlingPolicy) -> Self {
    self.webview_attributes.background_throttling = Some(policy);
    self
  }

  /// Whether JavaScript should be disabled.
  #[must_use]
  pub fn disable_javascript(mut self) -> Self {
    self.webview_attributes.javascript_disabled = true;
    self
  }

  /// Specifies the native scrollbar style to use with the webview.
  /// CSS styles that modify the scrollbar are applied on top of the native appearance configured here.
  ///
  /// Defaults to [`ScrollBarStyle::Default`], which is the browser default.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows**:
  ///   - [`ScrollBarStyle::FluentOverlay`] requires WebView2 Runtime version 125.0.2535.41 or higher,
  ///     and does nothing on older versions.
  ///   - This option must be given the same value for all webviews that target the same data directory. Use
  ///     [`WebviewBuilder::data_directory`] to change data directories if needed.
  /// - **Linux / Android / iOS / macOS**: Unsupported. Only supports `Default` and performs no operation.
  #[must_use]
  pub fn scroll_bar_style(mut self, style: ScrollBarStyle) -> Self {
    self.webview_attributes = self.webview_attributes.scroll_bar_style(style);
    self
  }

  /// Controls the WebView's browser-level general autofill behavior.
  ///
  /// **This option does not disable password or credit card autofill.**
  ///
  /// When set to `false`, the WebView will not automatically populate
  /// general form fields using previously stored data such as addresses
  /// or contact information.
  ///
  /// By default, this is `true`.
  ///
  /// ## Platform-specific
  ///
  /// - **Windows**: Supported. WebView2's autofill feature (called
  ///   "Suggestions") may not honor `autocomplete="off"` on input
  ///   elements in some cases.
  /// - **Linux / Android / iOS / macOS**: Unsupported and performs no
  ///   operation.
  #[must_use]
  pub fn general_autofill_enabled(mut self, enabled: bool) -> Self {
    self.webview_attributes = self.webview_attributes.general_autofill_enabled(enabled);
    self
  }

  /// Whether to show a link preview when long pressing on links. Available on macOS and iOS only.
  ///
  /// Default is true.
  ///
  /// See https://docs.rs/objc2-web-kit/latest/objc2_web_kit/struct.WKWebView.html#method.allowsLinkPreview
  ///
  /// ## Platform-specific
  ///
  /// - **Linux / Windows / Android:** Unsupported.
  #[cfg(target_os = "macos")]
  #[must_use]
  pub fn allow_link_preview(mut self, allow_link_preview: bool) -> Self {
    self.webview_attributes = self
      .webview_attributes
      .allow_link_preview(allow_link_preview);
    self
  }
  /// Whether to limit navigations to App-Bound Domains. This is necessary to
  /// enable Service Workers on iOS according to
  /// [StackOverflow](https://stackoverflow.com/questions/49673399/service-workers-unavailable-in-wkwebview-in-ios-11-3/64155509#64155509).
  ///
  /// Default is false.
  ///
  /// Note: If you pass in `true` make sure to add localhost and any [`registrable
  /// domains`](https://developer.mozilla.org/en-US/docs/Glossary/Registrable_domain)
  /// used in this webview to tauri-src/Info.ios.plist:
  ///
  /// ```xml
  /// <plist>
  /// <dict>
  ///     <key>WKAppBoundDomains</key>
  ///     <array>
  ///         <string>localhost</string>
  ///         <string>aregistrabledomain.example</string>
  ///     </array>
  /// </dict>
  /// </plist>
  /// ```
  ///
  /// You must add `localhost` if any webview with this set to true opens a
  /// local webpage, makes any localhost calls, or uses the isolation pattern
  /// because Tauri uses the `localhost` domain for hosting the application
  /// webpage, the IPC protocol, and the isolation pattern's iframe.
  ///
  /// Requests served through custom uri schemes are allowed so long as they use
  /// a registrable domain specified in the `WKAppBoundDomains` array for all the
  /// requests from the app, including requests for the `localhost` domain.
  ///
  /// In theory, you can whitelist an entire uri scheme by including the
  /// protocol name followed by a colon. For example, to allow all requests
  /// using a custom "stream" uri scheme (see [this tauri
  /// example](https://github.com/tauri-apps/tauri/blob/dev/examples/streaming/main.rs)),
  /// you could add `stream:` to the AppBoundDomains array. That said, I'm not
  /// sure whether Apple would let your app through app review if you do
  /// whitelist an entire protocol because this feature is not mentioned in
  /// [their blog post on App-Bound
  /// Domains](https://webkit.org/blog/10882/app-bound-domains/).
  ///
  /// See https://webkit.org/blog/10882/app-bound-domains/ and
  /// https://developer.apple.com/documentation/webkit/wkwebviewconfiguration/limitsnavigationstoappbounddomains
  /// for the official documentation on App-Bound Domains.
  ///
  /// ## Platform-specific
  ///
  /// - **iOS**: Supported since version 14.0+.
  /// - **Linux / Windows / Android / MacOS:** Unsupported.
  #[must_use]
  pub fn limit_navigations_to_app_bound_domains(mut self, limit_navigations: bool) -> Self {
    self.webview_attributes = self
      .webview_attributes
      .limit_navigations_to_app_bound_domains(limit_navigations);
    self
  }

  /// Allows overriding the keyboard accessory view on iOS.
  /// Returning `None` effectively removes the view.
  ///
  /// The closure parameter is the webview instance.
  ///
  /// The accessory view is the view that appears above the keyboard when a text input element is focused.
  /// It usually displays a view with "Done", "Next" buttons.
  ///
  /// # Stability
  ///
  /// This relies on [`objc2_ui_kit`] which does not provide a stable API yet, so it can receive breaking changes in minor releases.
  #[cfg(target_os = "ios")]
  pub fn with_input_accessory_view_builder<
    F: Fn(&objc2_ui_kit::UIView) -> Option<objc2::rc::Retained<objc2_ui_kit::UIView>>
      + Send
      + Sync
      + 'static,
  >(
    mut self,
    builder: F,
  ) -> Self {
    self
      .webview_attributes
      .input_accessory_view_builder
      .replace(tauri_runtime::webview::InputAccessoryViewBuilder::new(
        Box::new(builder),
      ));
    self
  }

  /// Set the environment for the webview.
  /// Useful if you need to share the same environment, for instance when using the [`Self::on_new_window`].
  #[cfg(all(feature = "wry", windows))]
  pub fn with_environment(
    mut self,
    environment: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
  ) -> Self {
    self.webview_attributes.environment.replace(environment);
    self
  }

  /// Creates a new webview sharing the same web process with the provided webview.
  /// Useful if you need to link a webview to another, for instance when using the [`Self::on_new_window`].
  #[cfg(all(
    feature = "wry",
    any(
      target_os = "linux",
      target_os = "dragonfly",
      target_os = "freebsd",
      target_os = "netbsd",
      target_os = "openbsd",
    )
  ))]
  pub fn with_related_view(mut self, related_view: webkit2gtk::WebView) -> Self {
    self.webview_attributes.related_view.replace(related_view);
    self
  }

  /// Set the webview configuration.
  /// Useful if you need to share the use a predefined webview configuration, for instance when using the [`Self::on_new_window`].
  #[cfg(target_os = "macos")]
  pub fn with_webview_configuration(
    mut self,
    webview_configuration: objc2::rc::Retained<objc2_web_kit::WKWebViewConfiguration>,
  ) -> Self {
    self
      .webview_attributes
      .webview_configuration
      .replace(webview_configuration);
    self
  }
}

/// Webview.
#[default_runtime(crate::Wry, wry)]
pub struct Webview<R: Runtime> {
  pub(crate) window: Arc<Mutex<Window<R>>>,
  /// The webview created by the runtime.
  pub(crate) webview: DetachedWebview<EventLoopMessage, R>,
  /// The manager to associate this webview with.
  pub(crate) manager: Arc<AppManager<R>>,
  pub(crate) app_handle: AppHandle<R>,
  pub(crate) resources_table: Arc<Mutex<ResourceTable>>,
  // Shared across handles and document reloads; serializes absolute and relative setters.
  zoom_level: Arc<Mutex<f64>>,
  use_https_scheme: bool,
}

impl<R: Runtime> std::fmt::Debug for Webview<R> {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("Window")
      .field("window", &self.window.lock().unwrap())
      .field("webview", &self.webview)
      .field("use_https_scheme", &self.use_https_scheme)
      .finish()
  }
}

impl<R: Runtime> Clone for Webview<R> {
  fn clone(&self) -> Self {
    Self {
      window: self.window.clone(),
      webview: self.webview.clone(),
      manager: self.manager.clone(),
      app_handle: self.app_handle.clone(),
      resources_table: self.resources_table.clone(),
      zoom_level: self.zoom_level.clone(),
      use_https_scheme: self.use_https_scheme,
    }
  }
}

impl<R: Runtime> Hash for Webview<R> {
  /// Only use the [`Webview`]'s label to represent its hash.
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.webview.label.hash(state)
  }
}

impl<R: Runtime> Eq for Webview<R> {}
impl<R: Runtime> PartialEq for Webview<R> {
  /// Only use the [`Webview`]'s label to compare equality.
  fn eq(&self, other: &Self) -> bool {
    self.webview.label.eq(&other.webview.label)
  }
}

/// Base webview functions.
impl<R: Runtime> Webview<R> {
  /// Whether this webview instance is still registered on the manager.
  ///
  /// Returns false once the webview is closed, even if a new webview with the same label exists.
  pub(crate) fn is_registered(&self) -> bool {
    self
      .manager
      .get_webview(self.label())
      // clones share the resources table, so it identifies the webview instance
      .is_some_and(|w| Arc::ptr_eq(&w.resources_table, &self.resources_table))
  }

  /// Create a new webview that is attached to the window.
  pub(crate) fn new(
    window: Window<R>,
    webview: DetachedWebview<EventLoopMessage, R>,
    use_https_scheme: bool,
  ) -> Self {
    Self {
      manager: window.manager.clone(),
      app_handle: window.app_handle.clone(),
      window: Arc::new(Mutex::new(window)),
      webview,
      resources_table: Default::default(),
      zoom_level: Arc::new(Mutex::new(1.)),
      use_https_scheme,
    }
  }

  /// Initializes a webview builder with the given window label and URL to load on the webview.
  ///
  /// Data URLs are only supported with the `webview-data-url` feature flag.
  #[cfg(feature = "unstable")]
  #[cfg_attr(docsrs, doc(cfg(feature = "unstable")))]
  pub fn builder<L: Into<String>>(label: L, url: WebviewUrl) -> WebviewBuilder<R> {
    WebviewBuilder::new(label.into(), url)
  }

  /// Runs the given closure on the main thread.
  pub fn run_on_main_thread<F: FnOnce() + Send + 'static>(&self, f: F) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .run_on_main_thread(f)
      .map_err(Into::into)
  }

  /// The webview label.
  pub fn label(&self) -> &str {
    &self.webview.label
  }

  /// Whether the webview was configured to use the HTTPS scheme or not.
  pub(crate) fn use_https_scheme(&self) -> bool {
    self.use_https_scheme
  }

  /// Registers a webview event listener.
  pub fn on_webview_event<F: Fn(&WebviewEvent) + Send + 'static>(&self, f: F) {
    self
      .webview
      .dispatcher
      .on_webview_event(move |event| f(&event.clone().into()));
  }

  /// Resolves the given command scope for this webview on the currently loaded URL.
  ///
  /// If the command is not allowed, returns None.
  ///
  /// If the scope cannot be deserialized to the given type, an error is returned.
  ///
  /// In a command context this can be directly resolved from the command arguments via [CommandScope]:
  ///
  /// ```
  /// use tauri::ipc::CommandScope;
  ///
  /// #[derive(Debug, serde::Deserialize)]
  /// struct ScopeType {
  ///   some_value: String,
  /// }
  /// #[tauri::command]
  /// fn my_command(scope: CommandScope<ScopeType>) {
  ///   // check scope
  /// }
  /// ```
  ///
  /// # Examples
  ///
  /// ```
  /// use tauri::Manager;
  ///
  /// #[derive(Debug, serde::Deserialize)]
  /// struct ScopeType {
  ///   some_value: String,
  /// }
  ///
  /// tauri::Builder::default()
  ///   .setup(|app| {
  ///     let webview = app.get_webview_window("main").unwrap();
  ///     let scope = webview.resolve_command_scope::<ScopeType>("my-plugin", "read");
  ///     Ok(())
  ///   });
  /// ```
  pub fn resolve_command_scope<T: ScopeObject>(
    &self,
    plugin: &str,
    command: &str,
  ) -> crate::Result<Option<ResolvedScope<T>>> {
    let current_url = self.url()?;
    let is_local = self.is_local_url(&current_url);
    let origin = if is_local {
      Origin::Local
    } else {
      Origin::Remote { url: current_url }
    };

    let cmd_name = format!("plugin:{plugin}|{command}");
    let resolved_access = self
      .manager()
      .runtime_authority
      .lock()
      .unwrap()
      .resolve_access(&cmd_name, self.window().label(), self.label(), &origin);

    if let Some(access) = resolved_access {
      let scope_ids = access
        .iter()
        .filter_map(|cmd| cmd.scope_id)
        .collect::<Vec<_>>();

      let command_scope = CommandScope::resolve(self, scope_ids)?;
      let global_scope = GlobalScope::resolve(self, plugin)?;

      Ok(Some(ResolvedScope {
        global_scope,
        command_scope,
      }))
    } else {
      Ok(None)
    }
  }
}

/// Desktop webview setters and actions.
#[cfg(desktop)]
impl<R: Runtime> Webview<R> {
  /// Opens the dialog to prints the contents of the webview.
  /// Currently only supported on macOS on `wry`.
  /// `window.print()` works on all platforms.
  pub fn print(&self) -> crate::Result<()> {
    self.webview.dispatcher.print().map_err(Into::into)
  }

  /// Get the cursor position relative to the top-left hand corner of the desktop.
  ///
  /// Note that the top-left hand corner of the desktop is not necessarily the same as the screen.
  /// If the user uses a desktop with multiple monitors,
  /// the top-left hand corner of the desktop is the top-left hand corner of the main monitor on Windows and macOS
  /// or the top-left of the leftmost monitor on X11.
  ///
  /// The coordinates can be negative if the top-left hand corner of the window is outside of the visible screen region.
  pub fn cursor_position(&self) -> crate::Result<PhysicalPosition<f64>> {
    self.app_handle.cursor_position()
  }

  /// Closes this webview.
  pub fn close(&self) -> crate::Result<()> {
    self.webview.dispatcher.close()?;
    self.manager().on_webview_close(self.label());
    Ok(())
  }

  /// Resizes this webview.
  pub fn set_bounds(&self, bounds: tauri_runtime::dpi::Rect) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .set_bounds(bounds)
      .map_err(Into::into)
  }

  /// Resizes this webview.
  pub fn set_size<S: Into<Size>>(&self, size: S) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .set_size(size.into())
      .map_err(Into::into)
  }

  /// Sets this webviews's position.
  pub fn set_position<Pos: Into<Position>>(&self, position: Pos) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .set_position(position.into())
      .map_err(Into::into)
  }

  /// Focus the webview.
  pub fn set_focus(&self) -> crate::Result<()> {
    self.webview.dispatcher.set_focus().map_err(Into::into)
  }

  /// Hide the webview.
  pub fn hide(&self) -> crate::Result<()> {
    self.webview.dispatcher.hide().map_err(Into::into)
  }

  /// Show the webview.
  pub fn show(&self) -> crate::Result<()> {
    self.webview.dispatcher.show().map_err(Into::into)
  }

  /// Move the webview to the given window.
  ///
  /// The webview keeps its size and its position relative to the window client area,
  /// so you usually want to call [`Self::set_position`] and [`Self::set_size`] afterwards
  /// (or [`Self::set_auto_resize`] to let it follow the new parent window size).
  ///
  /// # Errors
  ///
  /// Returns [`Error::CannotReparentWebviewWindow`](crate::Error::CannotReparentWebviewWindow)
  /// when the `unstable` Cargo feature is disabled and either this webview or the target window
  /// belongs to a [`WebviewWindow`] - without that feature a window and its webview are a single
  /// object that cannot be split apart. With the `unstable` feature enabled any webview can be
  /// moved to any window.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```
use tauri::{LogicalPosition, LogicalSize, WebviewUrl};

tauri::Builder::default()
  .setup(|app| {
    let first = tauri::Window::builder(app, "first").build()?;
    let second = tauri::Window::builder(app, "second").build()?;

    let webview = first.add_child(
      tauri::webview::WebviewBuilder::new("child", WebviewUrl::App(Default::default())),
      LogicalPosition::new(0., 0.),
      LogicalSize::new(800., 600.),
    )?;

    // move the webview to the second window
    webview.reparent(&second)?;

    Ok(())
  });
```
  "####
  )]
  pub fn reparent(&self, window: &Window<R>) -> crate::Result<()> {
    #[cfg(not(feature = "unstable"))]
    {
      if self.window_ref().is_webview_window() || window.is_webview_window() {
        return Err(crate::Error::CannotReparentWebviewWindow);
      }
    }

    *self.window.lock().unwrap() = window.clone();
    self.webview.dispatcher.reparent(window.window.id)?;
    Ok(())
  }

  /// Sets whether the webview should automatically grow and shrink its size and position when the parent window resizes.
  ///
  /// Child webviews created with `Window::add_child` (`unstable` feature) have a fixed position and size
  /// by default: resizing the window leaves them where they are. When auto resize is enabled, the webview bounds
  /// are scaled with the window client area, keeping the same proportions it had when auto resize was enabled.
  ///
  /// The same can be set when creating the webview with `WebviewBuilder::auto_resize`.
  ///
  /// This is a no-op for [`WebviewWindow`] webviews, which always fill their window.
  pub fn set_auto_resize(&self, auto_resize: bool) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .set_auto_resize(auto_resize)
      .map_err(Into::into)
  }

  /// Returns the bounds of the webviews's client area.
  pub fn bounds(&self) -> crate::Result<tauri_runtime::dpi::Rect> {
    self.webview.dispatcher.bounds().map_err(Into::into)
  }

  /// Returns the webview position.
  ///
  /// - For child webviews, returns the position of the top-left hand corner of the webviews's client area relative to the top-left hand corner of the parent window.
  /// - For webview window, returns the inner position of the window.
  pub fn position(&self) -> crate::Result<PhysicalPosition<i32>> {
    self.webview.dispatcher.position().map_err(Into::into)
  }

  /// Returns the physical size of the webviews's client area.
  pub fn size(&self) -> crate::Result<PhysicalSize<u32>> {
    self.webview.dispatcher.size().map_err(Into::into)
  }
}

/// Webview APIs.
impl<R: Runtime> Webview<R> {
  /// The window that is hosting this webview.
  pub fn window(&self) -> Window<R> {
    self.window.lock().unwrap().clone()
  }

  /// A reference to the window that is hosting this webview.
  pub fn window_ref(&self) -> MutexGuard<'_, Window<R>> {
    self.window.lock().unwrap()
  }

  /// Executes a closure, providing it with the webview handle that is specific to the current platform.
  ///
  /// The closure is executed on the main thread.
  ///
  /// Note that `webview2-com`, `webkit2gtk`, `objc2_web_kit` and similar crates may be updated in minor releases of Tauri.
  /// Therefore it's recommended to pin Tauri to at least a minor version when you're using `with_webview`.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::Manager;

tauri::Builder::default()
  .setup(|app| {
    let main_webview = app.get_webview("main").unwrap();
    main_webview.with_webview(|webview| {
      #[cfg(target_os = "linux")]
      {
        // see <https://docs.rs/webkit2gtk/2.0.0/webkit2gtk/struct.WebView.html>
        // and <https://docs.rs/webkit2gtk/2.0.0/webkit2gtk/trait.WebViewExt.html>
        use webkit2gtk::WebViewExt;
        webview.inner().set_zoom_level(4.);
      }

      #[cfg(windows)]
      unsafe {
        // see https://docs.rs/webview2-com/0.19.1/webview2_com/Microsoft/Web/WebView2/Win32/struct.ICoreWebView2Controller.html
        webview.controller().SetZoomFactor(4.).unwrap();
      }

      #[cfg(target_os = "macos")]
      unsafe {
        let view: &objc2_web_kit::WKWebView = &*webview.inner().cast();
        let controller: &objc2_web_kit::WKUserContentController = &*webview.controller().cast();
        let window: &objc2_app_kit::NSWindow = &*webview.ns_window().cast();

        view.setPageZoom(4.);
        controller.removeAllUserScripts();
        let bg_color = objc2_app_kit::NSColor::colorWithDeviceRed_green_blue_alpha(0.5, 0.2, 0.4, 1.);
        window.setBackgroundColor(Some(&bg_color));
      }

      #[cfg(target_os = "android")]
      {
        use jni::objects::JValue;
        webview.jni_handle().exec(|env, _, webview| {
          env.call_method(webview, "zoomBy", "(F)V", &[JValue::Float(4.)]).unwrap();
        })
      }
    });
    Ok(())
});
```
  "####
  )]
  #[cfg(feature = "wry")]
  #[cfg_attr(docsrs, doc(cfg(feature = "wry")))]
  pub fn with_webview<F: FnOnce(PlatformWebview) + Send + 'static>(
    &self,
    f: F,
  ) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .with_webview(|w| f(PlatformWebview(*w.downcast().unwrap())))
      .map_err(Into::into)
  }

  /// Returns the current url of the webview.
  pub fn url(&self) -> crate::Result<Url> {
    self
      .webview
      .dispatcher
      .url()
      .map(|url| url.parse().map_err(crate::Error::InvalidUrl))?
  }

  /// Navigates the webview to the defined url.
  ///
  /// This is the Rust equivalent of setting `window.location` on the frontend and behaves like any other
  /// top-level navigation:
  ///
  /// - the navigation handler defined with `WebviewBuilder::on_navigation` and the
  ///   [`Plugin::on_navigation`](crate::plugin::Plugin::on_navigation) hooks are called and can cancel it;
  /// - the initialization scripts registered when the webview was created
  ///   (including Tauri's own IPC bridge) run again on the new document, so `window.__TAURI__` and the scripts
  ///   added with `WebviewBuilder::initialization_script` keep working after the navigation;
  /// - [`Builder::on_page_load`](crate::Builder::on_page_load) is triggered for the new document;
  /// - the ACL origin of the IPC changes with the URL: after navigating to a remote URL the webview can only
  ///   execute commands allowed by a capability whose `remote` context matches it.
  ///
  /// The navigation is asynchronous: this function returns as soon as the request is sent to the webview,
  /// the page is not loaded yet when it returns.
  pub fn navigate(&self, url: Url) -> crate::Result<()> {
    self.webview.dispatcher.navigate(url).map_err(Into::into)
  }

  /// Reloads the current page.
  ///
  /// Reloading re-runs the initialization scripts and triggers the navigation and page load hooks
  /// for the same URL, exactly like [`Self::navigate`] to [`Self::url`] would.
  /// In-memory state of the page (JavaScript variables, unsaved form data, channels created by the frontend)
  /// is lost, but cookies and other browsing data are kept - use [`Self::clear_all_browsing_data`] to clear those.
  pub fn reload(&self) -> crate::Result<()> {
    self.webview.dispatcher.reload().map_err(Into::into)
  }

  /// Converts a file path to a URL that can be loaded by this webview.
  ///
  /// This is the Rust equivalent of the JavaScript `convertFileSrc` function.
  ///
  /// The `protocol-asset` Cargo feature must be enabled and the file must be included in the
  /// [`app.security.assetProtocol`](https://v2.tauri.app/reference/config/#assetprotocolconfig)
  /// scope. The protocol origin must also be allowed by the relevant
  /// [`app.security.csp`](https://v2.tauri.app/reference/config/#csp-1) directive,
  /// e.g. `img-src 'self' asset: http://asset.localhost`.
  ///
  /// On Windows and Android the URL is `http://{protocol}.localhost/{path}`
  /// (or `https://` if the webview was built with [`WebviewBuilder::use_https_scheme`]);
  /// on macOS, Linux and iOS it is `{protocol}://localhost/{path}`.
  ///
  /// # Arguments
  ///
  /// * `path` - The file path to convert.
  /// * `protocol` - The custom protocol to use. Defaults to `asset`; you only need to set this
  ///   when using a protocol registered with [`Builder::register_uri_scheme_protocol`](crate::Builder::register_uri_scheme_protocol).
  ///
  /// # Errors
  ///
  /// Returns [`Error::NonUtf8Path`](crate::Error::NonUtf8Path) if the path is not valid UTF-8,
  /// since the asset protocol could not resolve such a URL back to the file.
  ///
  /// # Examples
  ///
  /// ```rust,no_run
  /// use tauri::Manager;
  /// tauri::Builder::default()
  ///   .setup(|app| {
  ///     let webview = app.get_webview_window("main").unwrap();
  ///     let video_path = app.path().app_data_dir()?.join("video.mp4");
  ///     let url = webview.convert_file_src(&video_path, None)?;
  ///     webview.eval(format!("document.querySelector('video').src = '{url}'"))?;
  ///     Ok(())
  ///   });
  /// ```
  pub fn convert_file_src<P: AsRef<Path>>(
    &self,
    path: P,
    protocol: Option<&str>,
  ) -> crate::Result<String> {
    let path = dunce::simplified(path.as_ref());
    let path = path
      .to_str()
      .ok_or_else(|| crate::Error::NonUtf8Path(path.to_path_buf()))?;
    Ok(format!(
      "{}/{}",
      crate::protocol::origin(protocol.unwrap_or("asset"), self.use_https_scheme),
      percent_encoding::utf8_percent_encode(path, crate::protocol::ENCODE_URI_COMPONENT)
    ))
  }

  fn is_local_url(&self, current_url: &Url) -> bool {
    // webview serves `http(s)://<protocol>.localhost` on the configured scheme only,
    // the other scheme goes to the network where `*.localhost` resolves to loopback
    let uses_https = self.use_https_scheme;

    // if from `tauri://` custom protocol
    (match &self.manager().custom_app_origin {
      Some(origin) => current_url.origin() == origin.origin(),
      None => {
        let protocol_url = self.manager().tauri_protocol_url(uses_https);
        current_url.scheme() == protocol_url.scheme()
        && current_url.domain() == protocol_url.domain()
      }
    }) ||

    // or if relative to `devUrl` or `frontendDist`
      self
          .manager()
          .get_app_url(uses_https)
          .make_relative(current_url)
          .is_some()

      // or from a custom protocol registered by the user
      || ({
        let scheme = current_url.scheme();
        let protocols = self.manager().webview.uri_scheme_protocols.lock().unwrap();

        #[cfg(all(not(windows), not(target_os = "android")))]
        let local = protocols.contains_key(scheme);

        // on window and android, custom protocols are `http://<protocol-name>.path/to/route`
        // so we check using the first part of the domain
        #[cfg(any(windows, target_os = "android"))]
        let local = {
          // the custom app origin is always https, but other protocols follow `use_https_scheme`
          let scheme = scheme == if uses_https { "https" } else { "http" };
          // `tauri` is checked above, and is not served from `tauri.localhost` with a custom app origin
          let protocol = current_url
            .domain()
            .and_then(|d| d.strip_suffix(".localhost"))
            .filter(|protocol| *protocol != "tauri")
            .is_some_and(|protocol| protocols.contains_key(protocol));

          scheme && protocol
        };

        local
      })
  }

  /// Handles this window receiving an [`InvokeRequest`].
  pub fn on_message(self, request: InvokeRequest, responder: Box<OwnedInvokeResponder<R>>) {
    let manager = self.manager_owned();
    let is_local = self.is_local_url(&request.url);

    // ensure the passed key matches what our manager should have injected
    let expected = manager.invoke_key();
    if request.invoke_key != expected {
      #[cfg(feature = "tracing")]
      tracing::error!(
        "__TAURI_INVOKE_KEY__ expected {expected} but received {}",
        request.invoke_key
      );

      #[cfg(not(feature = "tracing"))]
      eprintln!(
        "__TAURI_INVOKE_KEY__ expected {expected} but received {}",
        request.invoke_key
      );

      return;
    }

    let resolver = InvokeResolver::new(
      self.clone(),
      Arc::new(Mutex::new(Some(Box::new(
        move |webview: Webview<R>, cmd, response, callback, error| {
          responder(webview, cmd, response, callback, error);
        },
      )))),
      request.cmd.clone(),
      request.callback,
      request.error,
    );

    #[cfg(mobile)]
    let app_handle = self.app_handle.clone();

    let message = InvokeMessage::new(self, request.cmd.to_string(), request.body, request.headers);

    let acl_origin = if is_local {
      Origin::Local
    } else {
      Origin::Remote {
        url: request.url.clone(),
      }
    };
    let (resolved_acl, has_app_acl_manifest) = {
      let runtime_authority = manager.runtime_authority.lock().unwrap();
      let acl = runtime_authority.resolve_access(
        &request.cmd,
        message.webview.window_ref().label(),
        message.webview.label(),
        &acl_origin,
      );
      (acl, runtime_authority.has_app_manifest())
    };

    let mut invoke = Invoke {
      message,
      resolver: resolver.clone(),
      acl: resolved_acl,
    };

    let plugin_command = request.cmd.strip_prefix("plugin:").map(|raw_command| {
      let mut tokens = raw_command.split('|');
      // safe to unwrap: split always has a least one item
      let plugin = tokens.next().unwrap();
      let command = tokens.next().map(|c| c.to_string()).unwrap_or_default();
      (plugin, command)
    });

    // Check ACL on plugin commands, when the app defined its ACL manifest,
    // or when the request comes from a non-local (remote) origin.  This
    // ensures remote content can never reach custom commands unless an
    // explicit `remote` capability has been configured for them.
    if (plugin_command.is_some() || has_app_acl_manifest || !is_local)
      // TODO: Remove this special check in v3
      && request.cmd != crate::ipc::channel::FETCH_CHANNEL_DATA_COMMAND
      && invoke.acl.is_none()
    {
      #[cfg(debug_assertions)]
      {
        let (key, command_name) = plugin_command
          .clone()
          .unwrap_or_else(|| (tauri_utils::acl::APP_ACL_KEY, request.cmd.clone()));
        invoke.resolver.reject(
          manager
            .runtime_authority
            .lock()
            .unwrap()
            .resolve_access_message(
              key,
              &command_name,
              invoke.message.webview.window().label(),
              invoke.message.webview.label(),
              &acl_origin,
            ),
        );
      }
      #[cfg(not(debug_assertions))]
      invoke
        .resolver
        .reject(format!("Command {} not allowed by ACL", request.cmd));
      return;
    }

    if let Some((plugin, command_name)) = plugin_command {
      invoke.message.command = command_name;

      #[cfg(desktop)]
      let command = invoke.message.command.clone();

      #[cfg(mobile)]
      let message = invoke.message.clone();

      #[allow(unused_mut)]
      let mut handled = manager.run_plugin_invoke_handler(plugin, invoke);

      if handled {
        return;
      }

      #[cfg(mobile)]
      {
        fn load_channels<R: Runtime>(payload: &serde_json::Value, webview: &Webview<R>) {
          use std::str::FromStr;

          if let serde_json::Value::Object(map) = payload {
            for v in map.values() {
              if let serde_json::Value::String(s) = v {
                let _ = crate::ipc::JavaScriptChannelId::from_str(s)
                  .map(|id| id.channel_on::<R, ()>(webview.clone()));
              }
            }
          }
        }

        let payload = message.payload.into_json();
        // initialize channels
        load_channels(&payload, &message.webview);

        let resolver_ = resolver.clone();
        if let Err(e) = crate::plugin::mobile::run_command(
          plugin,
          &app_handle,
          None,
          heck::AsLowerCamelCase(message.command).to_string(),
          payload,
          move |response| match response {
            Ok(r) => resolver_.resolve(r),
            Err(e) => resolver_.reject(e),
          },
        ) {
          resolver.reject(e.to_string());
        }
      }

      #[cfg(desktop)]
      resolver.reject(format!("Command {command} not found"));
    } else {
      let command = invoke.message.command.clone();
      let handled = manager.run_invoke_handler(invoke);
      if !handled {
        resolver.reject(format!("Command {command} not found"));
      }
    }
  }

  /// Evaluates JavaScript on this window.
  pub fn eval(&self, js: impl Into<String>) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .eval_script(js.into())
      .map_err(Into::into)
  }

  /// Evaluate JavaScript with callback function on this webview.
  /// The evaluation result will be serialized into a JSON string and passed to the callback function.
  ///
  /// Exception is ignored because of the limitation on Windows. You can catch it yourself and return as string as a workaround.
  pub fn eval_with_callback(
    &self,
    js: impl Into<String>,
    callback: impl Fn(String) + Send + 'static,
  ) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .eval_script_with_callback(js.into(), callback)
      .map_err(Into::into)
  }

  /// Register a JS event listener and return its identifier.
  pub(crate) fn listen_js(
    &self,
    event: EventName<&str>,
    target: EventTarget,
    handler: CallbackFn,
  ) -> crate::Result<EventId> {
    let listeners = self.manager().listeners();

    let id = listeners.next_event_id();

    self.eval(crate::event::listen_js_script(
      listeners.listeners_object_name(),
      &serde_json::to_string(&target)?,
      event,
      id,
      handler,
    ))?;

    listeners.listen_js(event, self.label(), target, id);

    Ok(id)
  }

  /// Unregister a JS event listener.
  pub(crate) fn unlisten_js(&self, event: EventName<&str>, id: EventId) -> crate::Result<()> {
    let listeners = self.manager().listeners();

    listeners.unlisten_js(event, id);

    Ok(())
  }

  pub(crate) fn emit_js(&self, emit_args: &EmitArgs, ids: &[u32]) -> crate::Result<()> {
    self.eval(crate::event::emit_js_script(
      self.manager().listeners().function_name(),
      emit_args,
      &serde_json::to_string(ids)?,
    )?)?;
    Ok(())
  }

  /// Opens the developer tools window (Web Inspector).
  /// The devtools is only enabled on debug builds or with the `devtools` feature flag.
  ///
  /// ## Platform-specific
  ///
  /// - **macOS:** Only supported on macOS 10.15+.
  ///   This is a private API on macOS, so you cannot use this if your application will be published on the App Store.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::Manager;
tauri::Builder::default()
  .setup(|app| {
    #[cfg(debug_assertions)]
    app.get_webview("main").unwrap().open_devtools();
    Ok(())
  });
```
  "####
  )]
  #[cfg(any(debug_assertions, feature = "devtools"))]
  #[cfg_attr(docsrs, doc(cfg(any(debug_assertions, feature = "devtools"))))]
  pub fn open_devtools(&self) {
    self.webview.dispatcher.open_devtools();
  }

  /// Closes the developer tools window (Web Inspector).
  /// The devtools is only enabled on debug builds or with the `devtools` feature flag.
  ///
  /// ## Platform-specific
  ///
  /// - **macOS:** Only supported on macOS 10.15+.
  ///   This is a private API on macOS, so you cannot use this if your application will be published on the App Store.
  /// - **Windows:** Unsupported.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::Manager;
tauri::Builder::default()
  .setup(|app| {
    #[cfg(debug_assertions)]
    {
      let webview = app.get_webview("main").unwrap();
      webview.open_devtools();
      std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(10));
        webview.close_devtools();
      });
    }
    Ok(())
  });
```
  "####
  )]
  #[cfg(any(debug_assertions, feature = "devtools"))]
  #[cfg_attr(docsrs, doc(cfg(any(debug_assertions, feature = "devtools"))))]
  pub fn close_devtools(&self) {
    self.webview.dispatcher.close_devtools();
  }

  /// Checks if the developer tools window (Web Inspector) is opened.
  /// The devtools is only enabled on debug builds or with the `devtools` feature flag.
  ///
  /// ## Platform-specific
  ///
  /// - **macOS:** Only supported on macOS 10.15+.
  ///   This is a private API on macOS, so you cannot use this if your application will be published on the App Store.
  /// - **Windows:** Unsupported.
  ///
  /// # Examples
  ///
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```rust,no_run
use tauri::Manager;
tauri::Builder::default()
  .setup(|app| {
    #[cfg(debug_assertions)]
    {
      let webview = app.get_webview("main").unwrap();
      if !webview.is_devtools_open() {
        webview.open_devtools();
      }
    }
    Ok(())
  });
```
  "####
  )]
  #[cfg(any(debug_assertions, feature = "devtools"))]
  #[cfg_attr(docsrs, doc(cfg(any(debug_assertions, feature = "devtools"))))]
  pub fn is_devtools_open(&self) -> bool {
    self
      .webview
      .dispatcher
      .is_devtools_open()
      .unwrap_or_default()
  }

  /// Set the webview zoom level
  ///
  /// ## Platform-specific:
  ///
  /// - **Android**: Not supported.
  /// - **macOS**: available on macOS 11+ only.
  /// - **iOS**: available on iOS 14+ only.
  pub fn set_zoom(&self, scale_factor: f64) -> crate::Result<()> {
    self.update_zoom(move |_| scale_factor)
  }

  #[cfg(desktop)]
  fn zoom_by(&self, delta: f64) -> crate::Result<()> {
    self.update_zoom(move |level| (level + delta).clamp(0.2, 10.))
  }

  fn update_zoom(&self, update: impl FnOnce(f64) -> f64 + Send + 'static) -> crate::Result<()> {
    let webview = self.clone();
    // Read/update the state where the native setter executes. Merely locking around
    // dispatch can let a queued worker setter overwrite a newer main-thread setter.
    self.run_on_main_thread(move || {
      let mut zoom_level = webview.zoom_level.lock().unwrap();
      let scale_factor = update(*zoom_level);
      match webview.webview.dispatcher.set_zoom(scale_factor) {
        Ok(()) => *zoom_level = scale_factor,
        Err(error) => log::error!("failed to set webview zoom: {error}"),
      }
    })
  }

  /// Specify the webview background color.
  ///
  /// ## Platform-specific:
  ///
  /// - **macOS / iOS**: Not implemented.
  /// - **Windows**:
  ///   - On Windows 7, transparency is not supported and the alpha value will be ignored.
  ///   - On Windows higher than 7: translucent colors are not supported so any alpha value other than `0` will be replaced by `255`
  pub fn set_background_color(&self, color: Option<Color>) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .set_background_color(color)
      .map_err(Into::into)
  }

  /// Clear all browsing data for this webview.
  ///
  /// This deletes every website data type the underlying webview knows about: cookies, local storage,
  /// session storage, IndexedDB databases, the HTTP cache and service workers. It does not reload the
  /// current page, so the document that is currently loaded keeps its in-memory state until it navigates
  /// or you call [`Self::reload`].
  ///
  /// The deletion is asynchronous on every platform: the data is not necessarily gone when this function returns.
  ///
  /// ## Platform-specific
  ///
  /// - **Linux**: the data is cleared for the whole WebKit web context, which is shared by every webview
  ///   using the same data directory, not only this one.
  /// - **macOS / iOS**: clears the [`WKWebsiteDataStore`] of this webview. Webviews created with a custom
  ///   [`WebviewBuilder::profile_identifier`] have their own store, so only that store is affected.
  /// - **Windows**: clears the WebView2 profile of this webview, which is shared by every webview using the
  ///   same data directory and [`WebviewBuilder::profile_identifier`]. Implemented with
  ///   `ICoreWebView2Profile2::ClearBrowsingDataAll`, so an error is returned
  ///   if the installed WebView2 runtime is too old to provide it.
  ///
  /// [`WKWebsiteDataStore`]: https://developer.apple.com/documentation/webkit/wkwebsitedatastore
  pub fn clear_all_browsing_data(&self) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .clear_all_browsing_data()
      .map_err(Into::into)
  }

  /// Returns all cookies in the runtime's cookie store including HTTP-only and secure cookies.
  ///
  /// Note that cookies will only be returned for URLs with an http or https scheme.
  /// Cookies set through javascript for local files
  /// (such as those served from the tauri://) protocol are not currently supported.
  ///
  /// # Stability
  ///
  /// See [Self::cookies].
  ///
  /// # Known issues
  ///
  /// See [Self::cookies].
  pub fn cookies_for_url(&self, url: Url) -> crate::Result<Vec<Cookie<'static>>> {
    self
      .webview
      .dispatcher
      .cookies_for_url(url)
      .map_err(Into::into)
  }

  /// Returns all cookies in the runtime's cookie store for all URLs including HTTP-only and secure cookies.
  ///
  /// Note that cookies will only be returned for URLs with an http or https scheme.
  /// Cookies set through javascript for local files
  /// (such as those served from the tauri://) protocol are not currently supported.
  ///
  /// # Stability
  ///
  /// The return value of this function leverages [`tauri_runtime::Cookie`] which re-exports the cookie crate.
  /// This dependency might receive updates in minor Tauri releases.
  ///
  /// # Known issues
  ///
  /// On Windows, this function deadlocks when used in a synchronous command or event handlers, see [the Webview2 issue].
  /// You should use `async` commands and separate threads when reading cookies.
  ///
  /// ## Platform-specific
  ///
  /// - **Android**: Unsupported, always returns an empty [`Vec`].
  ///
  /// [the Webview2 issue]: https://github.com/tauri-apps/wry/issues/583
  pub fn cookies(&self) -> crate::Result<Vec<Cookie<'static>>> {
    self.webview.dispatcher.cookies().map_err(Into::into)
  }

  /// Set a cookie for the webview.
  ///
  /// # Stability
  ///
  /// See [Self::cookies].
  pub fn set_cookie(&self, cookie: Cookie<'_>) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .set_cookie(cookie)
      .map_err(Into::into)
  }

  /// Delete a cookie for the webview.
  ///
  /// # Stability
  ///
  /// See [Self::cookies].
  pub fn delete_cookie(&self, cookie: Cookie<'_>) -> crate::Result<()> {
    self
      .webview
      .dispatcher
      .delete_cookie(cookie)
      .map_err(Into::into)
  }
}

impl<R: Runtime> Listener<R> for Webview<R> {
  /// Listen to an event on this webview.
  ///
  /// # Examples
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```
use tauri::{Manager, Listener};

tauri::Builder::default()
  .setup(|app| {
    let webview = app.get_webview("main").unwrap();
    webview.listen("component-loaded", move |event| {
      println!("webview just loaded a component");
    });

    Ok(())
  });
```
  "####
  )]
  fn listen<F>(&self, event: impl Into<String>, handler: F) -> EventId
  where
    F: Fn(Event) + Send + 'static,
  {
    let event = EventName::new(event.into()).unwrap();
    self.manager.listen(
      event,
      EventTarget::Webview {
        label: self.label().to_string(),
      },
      handler,
    )
  }

  /// Listen to an event on this webview only once.
  ///
  /// See [`Self::listen`] for more information.
  fn once<F>(&self, event: impl Into<String>, handler: F) -> EventId
  where
    F: FnOnce(Event) + Send + 'static,
  {
    let event = EventName::new(event.into()).unwrap();
    self.manager.once(
      event,
      EventTarget::Webview {
        label: self.label().to_string(),
      },
      handler,
    )
  }

  /// Unlisten to an event on this webview.
  ///
  /// # Examples
  #[cfg_attr(
    feature = "unstable",
    doc = r####"
```
use tauri::{Manager, Listener};

tauri::Builder::default()
  .setup(|app| {
    let webview = app.get_webview("main").unwrap();
    let webview_ = webview.clone();
    let handler = webview.listen("component-loaded", move |event| {
      println!("webview just loaded a component");

      // we no longer need to listen to the event
      // we also could have used `webview.once` instead
      webview_.unlisten(event.id());
    });

    // stop listening to the event when you do not need it anymore
    webview.unlisten(handler);

    Ok(())
  });
```
  "####
  )]
  fn unlisten(&self, id: EventId) {
    self.manager.unlisten(id)
  }
}

impl<R: Runtime> Emitter<R> for Webview<R> {}

impl<R: Runtime> Manager<R> for Webview<R> {
  fn resources_table(&self) -> MutexGuard<'_, ResourceTable> {
    self
      .resources_table
      .lock()
      .expect("poisoned window resources table")
  }
}

impl<R: Runtime> ManagerBase<R> for Webview<R> {
  fn manager(&self) -> &AppManager<R> {
    &self.manager
  }

  fn manager_owned(&self) -> Arc<AppManager<R>> {
    self.manager.clone()
  }

  fn runtime(&self) -> RuntimeOrDispatch<'_, R> {
    self.app_handle.runtime()
  }

  fn managed_app_handle(&self) -> &AppHandle<R> {
    &self.app_handle
  }

  #[cfg(target_os = "android")]
  fn activity_name(&self) -> Option<crate::Result<String>> {
    Some(self.window().activity_name())
  }

  #[cfg(target_os = "ios")]
  fn scene_identifier(&self) -> Option<crate::Result<String>> {
    Some(self.window().scene_identifier())
  }
}

impl<'de, R: Runtime> CommandArg<'de, R> for Webview<R> {
  /// Grabs the [`Webview`] from the [`CommandItem`]. This will never fail.
  fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
    Ok(command.message.webview())
  }
}

/// Resolved scope that can be obtained via [`Webview::resolve_command_scope`].
pub struct ResolvedScope<T: ScopeObject> {
  command_scope: CommandScope<T>,
  global_scope: GlobalScope<T>,
}

impl<T: ScopeObject> ResolvedScope<T> {
  /// The global plugin scope.
  pub fn global_scope(&self) -> &GlobalScope<T> {
    &self.global_scope
  }

  /// The command-specific scope.
  pub fn command_scope(&self) -> &CommandScope<T> {
    &self.command_scope
  }
}

#[cfg(test)]
mod tests {
  use url::Url;

  #[test]
  fn no_permission_handler_preserves_runtime_default() {
    use crate::test::{mock_builder, mock_context, noop_assets};

    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    let pending = super::WebviewBuilder::new("test", crate::WebviewUrl::default())
      .into_pending_webview(&app, "test")
      .unwrap();

    assert!(pending.permission_request_handler.is_none());
  }

  fn test_webview_window() -> crate::WebviewWindow<crate::test::MockRuntime> {
    use crate::test::{mock_builder, mock_context, noop_assets};

    // Create a mock app with proper context
    let app = mock_builder().build(mock_context(noop_assets())).unwrap();

    // Create a webview window
    crate::WebviewWindowBuilder::new(&app, "test", crate::WebviewUrl::default())
      .build()
      .unwrap()
  }

  #[cfg(desktop)]
  #[test]
  fn created_window_navigation_is_scoped() {
    let urls: Vec<tauri_utils::url::UrlScope> =
      serde_json::from_value(serde_json::json!(["https://allowed.com/**"])).unwrap();
    let handler = super::created_window_navigation_handler(std::sync::Arc::new(urls));

    assert!(handler(&"about:blank".parse().unwrap()));
    assert!(handler(&"https://allowed.com/page".parse().unwrap()));
    assert!(!handler(&"https://evil.com/".parse().unwrap()));
  }

  #[cfg(desktop)]
  #[test]
  fn zoom_shortcuts_share_programmatic_zoom_across_handles() {
    let window = test_webview_window();
    let webview = window.as_ref();
    webview.set_zoom(1.4).unwrap();
    // A reloaded document invokes the command on another handle of the same webview.
    let reloaded = webview.clone();
    reloaded.zoom_by(0.2).unwrap();
    assert!((*webview.zoom_level.lock().unwrap() - 1.6).abs() < 1e-10);
    reloaded.zoom_by(-0.2).unwrap();
    assert!((*webview.zoom_level.lock().unwrap() - 1.4).abs() < 1e-10);
    webview.set_zoom(1.).unwrap();
    reloaded.zoom_by(0.2).unwrap();
    assert!((*webview.zoom_level.lock().unwrap() - 1.2).abs() < 1e-10);
  }

  #[cfg(desktop)]
  #[test]
  fn zoom_shortcuts_clamp_without_changing_absolute_setters() {
    let window = test_webview_window();
    let webview = window.as_ref();
    webview.set_zoom(12.).unwrap();
    assert_eq!(*webview.zoom_level.lock().unwrap(), 12.);
    webview.zoom_by(0.2).unwrap();
    assert_eq!(*webview.zoom_level.lock().unwrap(), 10.);
    webview.set_zoom(0.1).unwrap();
    webview.zoom_by(-0.2).unwrap();
    assert_eq!(*webview.zoom_level.lock().unwrap(), 0.2);
  }

  #[cfg(desktop)]
  #[test]
  fn zoom_state_is_per_webview_and_serializes_concurrent_changes() {
    let window = test_webview_window();
    let webview = window.as_ref();
    let other = test_webview_window();
    std::thread::scope(|scope| {
      for _ in 0..10 {
        scope.spawn(|| webview.zoom_by(0.2).unwrap());
      }
    });
    assert!((*webview.zoom_level.lock().unwrap() - 3.).abs() < 1e-10);
    assert_eq!(*other.as_ref().zoom_level.lock().unwrap(), 1.);
  }

  #[cfg(desktop)]
  #[test]
  fn zoom_state_follows_main_thread_execution_order() {
    use crate::test::{mock_builder, mock_context, noop_assets};

    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    let window = crate::WebviewWindowBuilder::new(&app, "test", crate::WebviewUrl::default())
      .build()
      .unwrap();
    app.run(move |_, event| {
      if matches!(event, crate::RunEvent::Ready) {
        let worker = window.as_ref().clone();
        std::thread::spawn(move || worker.set_zoom(2.).unwrap())
          .join()
          .unwrap();
        // Main-thread dispatch executes inline, before the worker's queued setter.
        window.set_zoom(3.).unwrap();
        let check = window.clone();
        std::thread::spawn(move || {
          let webview = check.as_ref().clone();
          check
            .run_on_main_thread(move || {
              assert_eq!(*webview.zoom_level.lock().unwrap(), 2.);
              webview.zoom_by(0.2).unwrap();
              assert_eq!(*webview.zoom_level.lock().unwrap(), 2.2);
              webview.window().close().unwrap();
            })
            .unwrap();
        })
        .join()
        .unwrap();
      }
    });
  }

  #[test]
  fn webview_is_send_sync() {
    crate::test_utils::assert_send::<super::Webview>();
    crate::test_utils::assert_sync::<super::Webview>();
  }

  #[test]
  fn convert_file_src_matches_js() {
    use crate::test::{mock_builder, mock_context, noop_assets};

    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    let http = crate::WebviewWindowBuilder::new(&app, "http", crate::WebviewUrl::default())
      .build()
      .unwrap();
    let https = crate::WebviewWindowBuilder::new(&app, "https", crate::WebviewUrl::default())
      .use_https_scheme(true)
      .build()
      .unwrap();
    assert!(!http.webview.use_https_scheme());
    assert!(https.webview.use_https_scheme());

    // `encoded` is what `encodeURIComponent(path)` returns in JS
    #[cfg(windows)]
    let (path, encoded) = (
      r"C:\Users\me\my-file (1).mp4",
      "C%3A%5CUsers%5Cme%5Cmy-file%20(1).mp4",
    );
    #[cfg(not(windows))]
    let (path, encoded) = (
      "/home/me/my-file (1).mp4",
      "%2Fhome%2Fme%2Fmy-file%20(1).mp4",
    );

    let convert =
      |w: &crate::WebviewWindow<_>, protocol| w.convert_file_src(path, protocol).unwrap();

    #[cfg(any(windows, target_os = "android"))]
    {
      assert_eq!(
        convert(&http, None),
        format!("http://asset.localhost/{encoded}")
      );
      assert_eq!(
        convert(&https, None),
        format!("https://asset.localhost/{encoded}")
      );
      assert_eq!(
        convert(&http, Some("custom")),
        format!("http://custom.localhost/{encoded}")
      );
    }
    #[cfg(not(any(windows, target_os = "android")))]
    {
      assert_eq!(convert(&http, None), format!("asset://localhost/{encoded}"));
      assert_eq!(
        convert(&https, None),
        format!("asset://localhost/{encoded}")
      );
      assert_eq!(
        convert(&http, Some("custom")),
        format!("custom://localhost/{encoded}")
      );
    }
  }

  #[cfg(unix)]
  #[test]
  fn convert_file_src_rejects_non_utf8_path() {
    use std::os::unix::ffi::OsStrExt;

    let webview = test_webview_window();
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff.mp4"));
    assert!(matches!(
      webview.convert_file_src(path, None),
      Err(crate::Error::NonUtf8Path(_))
    ));
  }

  #[test]
  fn tauri_protocol_is_local() {
    let webview = test_webview_window().webview;

    #[cfg(all(not(windows), not(target_os = "android")))]
    assert!(webview.is_local_url(&Url::parse("tauri://localhost/").unwrap()));

    #[cfg(any(windows, target_os = "android"))]
    {
      assert!(webview.is_local_url(&Url::parse("http://tauri.localhost/").unwrap()));
      // wry doesn't serve the other scheme, it reaches whatever listens on loopback
      assert!(!webview.is_local_url(&Url::parse("https://tauri.localhost/").unwrap()));

      let https = crate::WebviewWindowBuilder::new(
        &webview.app_handle,
        "https",
        crate::WebviewUrl::default(),
      )
      .use_https_scheme(true)
      .build()
      .unwrap()
      .webview;
      assert!(https.is_local_url(&Url::parse("https://tauri.localhost/").unwrap()));
      assert!(!https.is_local_url(&Url::parse("http://tauri.localhost/").unwrap()));
    }
  }

  // On Windows/Android, custom protocols are served as `https://<name>.localhost/`.
  // We ensure only `.localhost` domains are accepted to prevent a subdomain being able to
  // impersonate a protocol name.
  #[cfg(any(windows, target_os = "android"))]
  #[test]
  fn windows_custom_protocol_rejects_spoofed_domain() {
    use crate::test::{mock_builder, mock_context, noop_assets};

    let app = mock_builder()
      .register_uri_scheme_protocol("myproto", |_, _| {
        http::Response::builder().body(Vec::new()).unwrap()
      })
      .build(mock_context(noop_assets()))
      .unwrap();
    let webview = crate::WebviewWindowBuilder::new(&app, "test", crate::WebviewUrl::default())
      .build()
      .unwrap()
      .webview;

    let url = |s| Url::parse(s).unwrap();

    // Legitimate Windows custom protocol URL
    assert!(webview.is_local_url(&url("http://myproto.localhost/")));

    // The scheme the webview doesn't use is not served by wry — must NOT be local.
    assert!(!webview.is_local_url(&url("https://myproto.localhost/")));

    // Attacker domain that starts with a registered protocol name — must NOT be local.
    assert!(!webview.is_local_url(&url("http://myproto.evil.com/")));

    // Subdomain of .localhost with unregistered name — must NOT be local
    assert!(!webview.is_local_url(&url("http://notregistered.localhost/")));
  }

  /// Invokes the unregistered `any_custom_command` from `url`.
  fn invoke_custom_command(
    webview: &crate::WebviewWindow<crate::test::MockRuntime>,
    url: &str,
  ) -> Result<crate::ipc::InvokeResponseBody, serde_json::Value> {
    crate::test::get_ipc_response(
      webview,
      crate::webview::InvokeRequest {
        cmd: "any_custom_command".into(),
        callback: crate::ipc::CallbackFn(0),
        error: crate::ipc::CallbackFn(1),
        url: url.parse().unwrap(),
        body: crate::ipc::InvokeBody::default(),
        headers: Default::default(),
        invoke_key: crate::test::INVOKE_KEY.to_string(),
      },
    )
  }

  /// Custom (non-plugin) commands must be rejected when the IPC request
  /// originates from a remote URL, even when no `AppManifest` has been
  /// configured.  Only local (bundled) origins should be able to reach
  /// custom commands.
  #[test]
  fn remote_origin_blocked_for_custom_commands_without_app_manifest() {
    use crate::test::{mock_builder, mock_context, noop_assets};

    let app = mock_builder().build(mock_context(noop_assets())).unwrap();

    let webview = crate::WebviewWindowBuilder::new(&app, "main", Default::default())
      .build()
      .unwrap();

    // Request from a remote origin for a custom (non-plugin) command
    // - should be rejected even without an AppManifest.
    let remote_result = invoke_custom_command(&webview, "https://evil.com");
    assert!(
      remote_result.is_err(),
      "custom command should be rejected from a remote origin"
    );

    // Same command from the local origin - should NOT be rejected by the
    // remote-origin guard (it may still fail because the command doesn't
    // exist, but the error message will be different).
    let local_result = invoke_custom_command(&webview, "tauri://localhost");
    // The local request should either succeed or fail for a reason OTHER
    // than "not allowed from remote context".
    if let Err(e) = &local_result {
      let msg = e.to_string();
      assert!(
        !msg.contains("not allowed from remote context"),
        "local origin should not be blocked by the remote-origin guard, got: {msg}"
      );
    }
  }

  fn android_tauri_protocol_hostname_app(
    builder: crate::Builder<crate::test::MockRuntime>,
  ) -> crate::App<crate::test::MockRuntime> {
    let mut context = crate::test::mock_context(crate::test::noop_assets());
    context.config_mut().app.android_tauri_protocol_hostname =
      Some("app.example.com".parse().unwrap());
    builder.build(context).unwrap()
  }

  #[test]
  fn android_tauri_protocol_hostname_serves_app_from_custom_origin() {
    let app = android_tauri_protocol_hostname_app(crate::test::mock_builder());

    for (label, url, https, expected) in [
      (
        "main",
        crate::WebviewUrl::default(),
        false,
        "https://app.example.com/",
      ),
      (
        "https",
        crate::WebviewUrl::default(),
        true,
        "https://app.example.com/",
      ),
      (
        "page",
        crate::WebviewUrl::App("nested/page.html".into()),
        false,
        "https://app.example.com/nested/page.html",
      ),
      (
        "custom-protocol",
        crate::WebviewUrl::CustomProtocol(
          Url::parse("tauri://localhost/page.html?q=1#top").unwrap(),
        ),
        false,
        "https://app.example.com/page.html?q=1#top",
      ),
    ] {
      let window = crate::WebviewWindowBuilder::new(&app, label, url)
        .use_https_scheme(https)
        .build()
        .unwrap();
      assert_eq!(window.url().unwrap().as_str(), expected, "{label}");
      // the custom app origin doesn't force https on the other protocols
      assert_eq!(window.webview.use_https_scheme(), https, "{label}");
    }
  }

  #[test]
  fn android_tauri_protocol_hostname_is_local_only_for_exact_origin() {
    // a user `tauri` protocol must not make `tauri.localhost` local again
    let app = android_tauri_protocol_hostname_app(
      crate::test::mock_builder()
        .register_uri_scheme_protocol("tauri", |_, _| http::Response::new(Vec::new()))
        .register_uri_scheme_protocol("custom", |_, _| http::Response::new(Vec::new())),
    );
    let webview = crate::WebviewWindowBuilder::new(&app, "test", crate::WebviewUrl::default())
      .build()
      .unwrap()
      .webview;

    let url = |s| Url::parse(s).unwrap();

    assert!(webview.is_local_url(&url("https://app.example.com/")));
    assert!(webview.is_local_url(&url("https://APP.example.com:443/index.html?q=1#top")));
    // userinfo is not part of the origin, wry answers such requests with 403 Forbidden
    assert!(webview.is_local_url(&url("https://user@app.example.com/")));
    // other protocols keep their `http(s)://<protocol>.localhost` URLs
    #[cfg(any(windows, target_os = "android"))]
    {
      assert!(webview.is_local_url(&url("http://custom.localhost/")));
      assert!(!webview.is_local_url(&url("https://custom.localhost/")));
    }

    for remote in [
      "http://app.example.com/",
      "https://app.example.com:8443/",
      "wss://app.example.com/",
      "https://sub.app.example.com/",
      "https://app.example.com.evil.net/",
      "https://app.example.company/",
      "https://evil-app.example.com/",
      "https://tauri.localhost/",
      "https://tauri.localhost:8443/",
      "http://tauri.localhost/",
    ] {
      assert!(
        !webview.is_local_url(&url(remote)),
        "{remote} must be remote"
      );
    }
  }

  #[test]
  fn android_tauri_protocol_hostname_remote_origin_blocked_for_custom_commands() {
    let app = android_tauri_protocol_hostname_app(crate::test::mock_builder());
    let webview = crate::WebviewWindowBuilder::new(&app, "main", Default::default())
      .build()
      .unwrap();
    let invoke = |url| invoke_custom_command(&webview, url);

    for remote in ["http://app.example.com", "https://app.example.com:8443"] {
      let err = invoke(remote).expect_err("custom command must be rejected from a remote origin");
      assert!(
        err.to_string().contains("not allowed"),
        "{remote} must be rejected by the ACL, got: {err}"
      );
    }

    // the ACL lets the app origin through, so the unregistered command is looked up and not found
    let err = invoke("https://app.example.com")
      .expect_err("unregistered command must fail")
      .to_string();
    assert!(
      err.contains("Command any_custom_command not found"),
      "the app origin must reach command lookup, got: {err}"
    );
  }

  #[cfg(target_os = "macos")]
  #[test]
  fn test_webview_window_has_set_simple_fullscreen_method() {
    let webview_window = test_webview_window();

    // This should compile if set_simple_fullscreen exists
    let result = webview_window.set_simple_fullscreen(true);

    // We expect this to work without panicking
    assert!(result.is_ok(), "set_simple_fullscreen should succeed");
  }
}
