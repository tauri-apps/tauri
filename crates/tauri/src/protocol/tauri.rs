// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{borrow::Cow, sync::Arc};

#[cfg(all(dev, mobile))]
use std::{
  collections::HashMap,
  sync::{Mutex, OnceLock},
};

use http::{Request, Response as HttpResponse, StatusCode, header::CONTENT_TYPE};
use tauri_utils::config::HeaderAddition;

use crate::{
  Runtime,
  manager::AppManager,
  webview::{UriSchemeProtocolHandler, WebResourceRequestHandler},
};

#[cfg(all(dev, mobile))]
#[derive(Clone)]
struct CachedResponse {
  status: http::StatusCode,
  headers: http::HeaderMap,
  body: Vec<u8>,
}

pub fn get<R: Runtime>(
  manager: Arc<AppManager<R>>,
  window_origin: String,
  web_resource_request_handler: Option<Box<WebResourceRequestHandler>>,
) -> UriSchemeProtocolHandler {
  #[cfg(all(dev, mobile))]
  let (url, client, response_cache) = {
    let use_https = window_origin.starts_with("https");
    let mut url = manager.get_app_url(use_https).as_str().to_string();
    if url.ends_with('/') {
      url.pop();
    }

    #[allow(unused_mut)]
    let mut client_builder = reqwest::ClientBuilder::new();
    if use_https {
      #[cfg(feature = "rustls-tls")]
      if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
      }

      // we can't load env vars at runtime, gotta embed them in the lib
      #[allow(unused_variables)]
      if let Some(cert_pem) = option_env!("TAURI_DEV_ROOT_CERTIFICATE") {
        #[cfg(any(
          feature = "native-tls",
          feature = "native-tls-vendored",
          feature = "rustls-tls"
        ))]
        {
          log::info!("adding dev server root certificate");
          let certificate = reqwest::Certificate::from_pem(cert_pem.as_bytes())
            .expect("failed to parse TAURI_DEV_ROOT_CERTIFICATE");
          client_builder = client_builder.tls_certs_merge([certificate]);
        }

        #[cfg(not(any(
          feature = "native-tls",
          feature = "native-tls-vendored",
          feature = "rustls-tls"
        )))]
        {
          log::warn!(
            "the dev root-certificate-path option was provided, but you must enable one of the following Tauri features in Cargo.toml: native-tls, native-tls-vendored, rustls-tls"
          );
        }
      } else {
        log::warn!(
          "loading HTTPS URL; you might need to provide a certificate via the `dev --root-certificate-path` option. You must enable one of the following Tauri features in Cargo.toml: native-tls, native-tls-vendored, rustls-tls"
        );
      }
    }
    let lazy_client = LazyClient::new(client_builder);

    let response_cache = Mutex::new(HashMap::new());

    (url, lazy_client, response_cache)
  };

  let context = Arc::new(Context {
    manager,
    web_resource_request_handler,
    window_origin,
    #[cfg(all(dev, mobile))]
    client,
    #[cfg(all(dev, mobile))]
    url,
    #[cfg(all(dev, mobile))]
    response_cache,
  });

  Box::new(move |_, request, responder| {
    let context = context.clone();
    crate::async_runtime::spawn(async move {
      match get_response(&context, request).await {
        Ok(response) => responder.respond(response),
        Err(e) => responder.respond(
          HttpResponse::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .header(CONTENT_TYPE, mime::TEXT_PLAIN.essence_str())
            .header("Access-Control-Allow-Origin", &context.window_origin)
            .body(e.to_string().into_bytes())
            .unwrap(),
        ),
      }
    });
  })
}

struct Context<R: Runtime> {
  manager: Arc<AppManager<R>>,
  window_origin: String,
  web_resource_request_handler: Option<Box<WebResourceRequestHandler>>,

  #[cfg(all(dev, mobile))]
  url: String,
  #[cfg(all(dev, mobile))]
  client: LazyClient,
  #[cfg(all(dev, mobile))]
  response_cache: Mutex<HashMap<String, CachedResponse>>,
}

/// Holds the configured [`reqwest::ClientBuilder`] until the [`reqwest::Client`] is actually
/// needed (only when proxying to the dev server), then builds and caches it for reuse.
#[cfg(all(dev, mobile))]
struct LazyClient {
  builder: Mutex<Option<reqwest::ClientBuilder>>,
  client: OnceLock<reqwest::Client>,
}

#[cfg(all(dev, mobile))]
impl LazyClient {
  fn new(builder: reqwest::ClientBuilder) -> Self {
    Self {
      builder: Mutex::new(Some(builder)),
      client: OnceLock::new(),
    }
  }

  /// Builds the client on first use and caches it for subsequent calls.
  fn get(&self) -> &reqwest::Client {
    self.client.get_or_init(|| {
      self
        .builder
        .lock()
        .unwrap()
        .take()
        .expect("HTTP client builder already consumed")
        .build()
        .unwrap()
    })
  }
}

async fn get_response<R: Runtime>(
  context: &Context<R>,
  request: Request<Vec<u8>>,
) -> Result<HttpResponse<Cow<'static, [u8]>>, Box<dyn std::error::Error>> {
  let Context {
    manager,
    web_resource_request_handler,
    window_origin,
    #[cfg(all(dev, mobile))]
    client,
    #[cfg(all(dev, mobile))]
    url,
    #[cfg(all(dev, mobile))]
    response_cache,
  } = context;

  let builder = HttpResponse::builder()
    .add_configured_headers(manager.config.app.security.headers.as_ref())
    .header("Access-Control-Allow-Origin", window_origin);

  let mut response = match request.uri() {
    #[cfg(all(dev, mobile))]
    uri if manager.assets.iter().next().is_none() => {
      let path = uri
        .path_and_query()
        .map(|path| path.as_str().to_string())
        .unwrap_or_default();
      proxy_dev_request(client.get(), url, response_cache, path, builder, &request).await?
    }
    uri => {
      // Use the URI path for assets regardless of the runtime's custom scheme URL format.
      let use_https_scheme = uri.scheme() == Some(&http::uri::Scheme::HTTPS);
      let asset = manager.get_asset(uri.path().to_string(), use_https_scheme)?;
      let mut builder = builder.header(CONTENT_TYPE, &asset.mime_type);
      if let Some(csp) = &asset.csp_header {
        builder = builder.header("Content-Security-Policy", csp);
      }
      builder.body(asset.bytes.into())?
    }
  };

  if let Some(handler) = &web_resource_request_handler {
    handler(request, &mut response);
  }

  Ok(response)
}

#[cfg(all(dev, mobile))]
async fn proxy_dev_request(
  client: &reqwest::Client,
  url: &str,
  response_cache: &Mutex<HashMap<String, CachedResponse>>,
  path: String,
  mut builder: http::response::Builder,
  request: &Request<Vec<u8>>,
) -> Result<HttpResponse<Cow<'static, [u8]>>, Box<dyn std::error::Error>> {
  let url = format!(
    "{}/{}",
    url.trim_end_matches('/'),
    path.trim_start_matches('/')
  );

  let mut proxy_builder = client.request(request.method().clone(), &url);
  for (name, value) in request.headers() {
    proxy_builder = proxy_builder.header(name, value);
  }
  proxy_builder = proxy_builder.body(request.body().clone());

  let response = proxy_builder.send().await.map_err(|e|{
    let error_message = format!(
      "Failed to request {url}: {e}{}",
      if let Some(s) = e.status() {
        format!("status code: {}", s.as_u16())
      } else if cfg!(target_os = "ios") {
        let is_localhost = url::Url::parse(&url)
          .ok()
          .and_then(|u| u.host_str().map(|h| matches!(h, "localhost" | "127.0.0.1" | "[::1]")))
          .unwrap_or(false);
        if is_localhost {
          ", the development server URL points to localhost, which on a physical device resolves to the device itself rather than your machine. Run `tauri ios dev --host` to expose the development server on your network address (it must be configured to listen on the `TAURI_DEV_HOST` address). If you are running on a simulator, make sure the development server is running.".to_string()
        } else {
          ", did you grant local network permissions? That is required to reach the development server. Please grant the permission via the prompt or in `Settings > Privacy & Security > Local Network` and restart the app. See https://support.apple.com/en-us/102229 for more information.".to_string()
        }
      } else {
        "".to_string()
      }
    );
    log::error!("{error_message}");
    error_message
  })?;

  let status = response.status();

  if status == http::StatusCode::NOT_MODIFIED
    && let Some(response) = response_cache.lock().unwrap().get(&url).cloned()
  {
    for (name, value) in &response.headers {
      builder = builder.header(name, value);
    }

    return Ok(builder.status(response.status).body(response.body.into())?);
  }

  let headers = response.headers().clone();
  let body = response.bytes().await?.to_vec();
  let response = CachedResponse {
    status,
    headers,
    body,
  };

  response_cache
    .lock()
    .unwrap()
    .insert(url.clone(), response.clone());

  for (name, value) in &response.headers {
    builder = builder.header(name, value);
  }

  builder
    .status(response.status)
    .body(response.body.into())
    .map_err(Into::into)
}
