// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{
  collections::HashMap,
  str::FromStr,
  sync::{
    Arc, Mutex,
    atomic::{AtomicU32, AtomicUsize, Ordering},
  },
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
  Manager, Runtime, State, Webview, command,
  ipc::{CommandArg, CommandItem},
  plugin::{Builder as PluginBuilder, TauriPlugin},
};

use super::{
  CallbackFn, InvokeError, InvokeResponseBody, IpcResponse, Request, Response,
  format_callback::format_raw_js,
};

pub const IPC_PAYLOAD_PREFIX: &str = "__CHANNEL__:";
// TODO: Change this to `channel` in v3
pub const CHANNEL_PLUGIN_NAME: &str = "__TAURI_CHANNEL__";
// TODO: Change this to `plugin:channel|fetch` in v3
pub const FETCH_CHANNEL_DATA_COMMAND: &str = "plugin:__TAURI_CHANNEL__|fetch";
const CHANNEL_ID_HEADER_NAME: &str = "Tauri-Channel-Id";

/// Maximum size a JSON we should send directly without going through the fetch process
// Eval stays faster than fetch up to this size on Android System WebView and WebView2,
// where fetch has a higher fixed cost per call than on WKWebView and WebKitGTK
#[cfg(any(target_os = "android", windows))]
const MAX_JSON_DIRECT_EXECUTE_THRESHOLD: usize = 65536;
// On WKWebView and WebKitGTK, arrays of objects become faster through fetch close to this size
#[cfg(not(any(target_os = "android", windows)))]
const MAX_JSON_DIRECT_EXECUTE_THRESHOLD: usize = 8192;
// Eval of raw bytes stays faster than fetch up to this size on Android System WebView and WebView2
#[cfg(any(target_os = "android", windows))]
const MAX_RAW_DIRECT_EXECUTE_THRESHOLD: usize = 16384;
// 1024 byte payload runs  roughly 30% faster through eval than through fetch on macOS
#[cfg(not(any(target_os = "android", windows)))]
const MAX_RAW_DIRECT_EXECUTE_THRESHOLD: usize = 1024;

static CHANNEL_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Maps channel ids to pending data that must be sent to the JavaScript side via the IPC.
///
/// Scoped per webview: each webview has its own id sequence and lookups only
/// ever touch the calling webview's entries.
#[derive(Default, Clone)]
pub struct ChannelDataIpcQueue(Arc<Mutex<HashMap<String, WebviewChannelDataQueue>>>);

/// Pending channel data of one webview.
#[derive(Default)]
struct WebviewChannelDataQueue {
  next_id: u32,
  entries: HashMap<u32, InvokeResponseBody>,
}

impl ChannelDataIpcQueue {
  /// Stores the body for the given webview and returns its id.
  ///
  /// Ids are sequential per webview and only address that webview's entries.
  #[cfg(test)]
  fn insert(&self, webview_label: &str, body: InvokeResponseBody) -> u32 {
    self.insert_if(webview_label, body, || true).unwrap()
  }

  /// Stores the body for the given webview and returns its id, unless `is_alive` returns false.
  ///
  /// `is_alive` runs under the queue lock, so a webview closing concurrently either fails the check
  /// or has the entry purged by [`Self::remove_webview_entries`] right after.
  fn insert_if(
    &self,
    webview_label: &str,
    body: InvokeResponseBody,
    is_alive: impl FnOnce() -> bool,
  ) -> Option<u32> {
    let mut cache = self.0.lock().unwrap();
    if !is_alive() {
      return None;
    }
    let queue = cache.entry(webview_label.to_string()).or_default();
    let data_id = loop {
      let candidate = queue.next_id;
      queue.next_id = queue.next_id.wrapping_add(1);
      if !queue.entries.contains_key(&candidate) {
        break candidate;
      }
    };
    queue.entries.insert(data_id, body);
    Some(data_id)
  }

  /// Removes and returns the entry with the given id from the given webview's queue.
  fn remove(&self, webview_label: &str, data_id: u32) -> Option<InvokeResponseBody> {
    self
      .0
      .lock()
      .unwrap()
      .get_mut(webview_label)?
      .entries
      .remove(&data_id)
  }

  /// Drops all entries of the given webview.
  pub(crate) fn remove_webview_entries(&self, webview_label: &str) {
    self.0.lock().unwrap().remove(webview_label);
  }
}

/// An IPC channel, used to stream values from Rust to the frontend.
///
/// A command can only resolve once, so a channel is how you push an arbitrary number of messages
/// to the JavaScript side after the command returned: download progress, log lines, streamed
/// responses and so on. Each message is a `TSend` value, which must implement [`IpcResponse`]
/// (automatically implemented for every [`serde::Serialize`] type) and is delivered to the
/// `onmessage` handler of the matching `Channel` on the JavaScript side.
///
/// The usual flow is to create the channel on the frontend and pass it as a command argument,
/// since [`Channel`] implements [`CommandArg`]:
///
/// ```javascript
/// import { Channel, invoke } from '@tauri-apps/api/core'
///
/// const onProgress = new Channel()
/// onProgress.onmessage = (message) => console.log(message)
/// await invoke('download', { url, onProgress })
/// ```
///
/// A channel can also be created on the Rust side with [`Channel::new`], or resolved from an id
/// the frontend sent inside a bigger payload with [`JavaScriptChannelId::channel_on`].
///
/// Channels are cheap to clone (every clone refers to the same JavaScript callback) and can be
/// stored in the app state or moved to another thread to send messages later. When the last clone
/// of a channel created from the frontend is dropped, the JavaScript side is notified that no more
/// messages will arrive and the callback is unregistered.
///
/// # Ordering
///
/// The channel automatically orders the messages: every message carries the index it was sent with,
/// and the JavaScript side buffers out-of-order messages until the missing ones arrive, so the
/// `onmessage` handler always observes messages in the same order [`Channel::send`] was called.
/// See [`Builder::channel_interceptor`](crate::Builder::channel_interceptor) if you need to
/// intercept or replace this delivery mechanism.
///
/// # Raw payloads
///
/// Any [`serde::Serialize`] value is sent as JSON. To stream binary data without the JSON overhead,
/// send an [`InvokeResponseBody::Raw`] through a `Channel<InvokeResponseBody>` (the default type
/// parameter) or a [`Response`]: the payload is then received in JavaScript as an `ArrayBuffer`.
/// Note that a `Channel<Vec<u8>>` does *not* do this - `Vec<u8>` is `Serialize`,
/// so it is sent as a JSON array of numbers.
///
/// # Examples
///
/// Streaming progress to the frontend from a command:
///
/// ```rust
/// use tauri::ipc::Channel;
///
/// #[derive(Clone, serde::Serialize)]
/// #[serde(rename_all = "camelCase")]
/// struct DownloadProgress {
///   downloaded: usize,
///   content_length: usize,
/// }
///
/// #[tauri::command]
/// fn download(url: String, on_progress: Channel<DownloadProgress>) -> tauri::Result<()> {
///   let content_length = 1000;
///   for downloaded in (0..=content_length).step_by(100) {
///     on_progress.send(DownloadProgress { downloaded, content_length })?;
///   }
///   Ok(())
/// }
/// ```
///
/// Streaming binary chunks, received as `ArrayBuffer`s in JavaScript:
///
/// ```rust
/// use tauri::ipc::{Channel, InvokeResponseBody};
///
/// #[tauri::command]
/// fn read_file(on_chunk: Channel<InvokeResponseBody>) -> tauri::Result<()> {
///   for chunk in [vec![0u8; 16], vec![1u8; 16]] {
///     on_chunk.send(InvokeResponseBody::Raw(chunk))?;
///   }
///   Ok(())
/// }
/// ```
pub struct Channel<TSend = InvokeResponseBody> {
  inner: Arc<ChannelInner>,
  phantom: std::marker::PhantomData<TSend>,
}

#[cfg(feature = "specta")]
const _: () = {
  #[derive(specta::Type)]
  #[specta(remote = super::Channel)]
  #[allow(dead_code, non_camel_case_types)]
  struct TAURI_CHANNEL<TSend>(std::marker::PhantomData<TSend>);
};

impl<TSend> Clone for Channel<TSend> {
  fn clone(&self) -> Self {
    Self {
      inner: self.inner.clone(),
      phantom: self.phantom,
    }
  }
}

type OnDropFn = Option<Box<dyn Fn() + Send + Sync + 'static>>;
type OnMessageFn = Box<dyn Fn(InvokeResponseBody) -> crate::Result<()> + Send + Sync>;

struct ChannelInner {
  id: u32,
  on_message: OnMessageFn,
  on_drop: OnDropFn,
}

impl Drop for ChannelInner {
  fn drop(&mut self) {
    if let Some(on_drop) = &self.on_drop {
      on_drop();
    }
  }
}

impl<TSend> Serialize for Channel<TSend> {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    serializer.serialize_str(&format!("{IPC_PAYLOAD_PREFIX}{}", self.inner.id))
  }
}

/// The ID of a channel that was defined on the JavaScript layer.
///
/// Useful when expecting [`Channel`] as part of a JSON object instead of a top-level command argument.
///
/// # Examples
///
/// ```rust
/// use tauri::{ipc::JavaScriptChannelId, Runtime, Webview};
///
/// #[derive(serde::Deserialize)]
/// #[serde(rename_all = "camelCase")]
/// struct Button {
///   label: String,
///   on_click: JavaScriptChannelId,
/// }
///
/// #[tauri::command]
/// fn add_button<R: Runtime>(webview: Webview<R>, button: Button) {
///   let channel = button.on_click.channel_on(webview);
///   channel.send("clicked").unwrap();
/// }
/// ```
pub struct JavaScriptChannelId(CallbackFn);

impl FromStr for JavaScriptChannelId {
  type Err = &'static str;

  fn from_str(s: &str) -> Result<Self, Self::Err> {
    s.strip_prefix(IPC_PAYLOAD_PREFIX)
      .ok_or("invalid channel string")
      .and_then(|id| id.parse().map_err(|_| "invalid channel ID"))
      .map(|id| Self(CallbackFn(id)))
  }
}

fn format_channel_message(callback_id: u32, index: usize, payload: &str, raw: bool) -> String {
  use std::fmt::Write;

  let (prefix, suffix) = if raw {
    ("new Uint8Array(", ").buffer")
  } else {
    ("", "")
  };
  // Allow room for the callback, both decimal IDs and the optional typed array wrapper.
  let mut script = String::with_capacity(payload.len() + 128);
  write!(
    script,
    "window.__TAURI_INTERNALS__.runCallback({callback_id}, {{ message: {prefix}{payload}{suffix}, index: {index} }})"
  )
  .unwrap();
  script
}

impl JavaScriptChannelId {
  /// Gets a [`Channel`] for this channel ID on the given [`Webview`].
  pub fn channel_on<R: Runtime, TSend>(&self, webview: Webview<R>) -> Channel<TSend> {
    let callback_fn = self.0;
    let callback_id = callback_fn.0;

    let counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = counter.clone();
    let webview_clone = webview.clone();

    Channel::new_with_id(
      callback_id,
      Box::new(move |body| {
        let current_index = counter.fetch_add(1, Ordering::Relaxed);

        if let Some(interceptor) = &webview.manager.channel_interceptor {
          if interceptor(&webview, callback_fn, current_index, &body) {
            return Ok(());
          }
        }

        match body {
          // Don't go through the fetch process if the payload is small
          InvokeResponseBody::Json(json_string)
            if json_string.len() < MAX_JSON_DIRECT_EXECUTE_THRESHOLD =>
          {
            webview.eval(format_channel_message(
              callback_id,
              current_index,
              &json_string,
              false,
            ))?;
          }
          InvokeResponseBody::Raw(bytes) if bytes.len() < MAX_RAW_DIRECT_EXECUTE_THRESHOLD => {
            let bytes_as_json_array = serde_json::to_string(&bytes)?;
            webview.eval(format_channel_message(
              callback_id,
              current_index,
              &bytes_as_json_array,
              true,
            ))?;
          }
          // use the fetch API to speed up larger response payloads
          _ => {
            // the webview was closed (or replaced by a new one with the same label),
            // so nothing would ever fetch this data
            let Some(data_id) =
              webview
                .state::<ChannelDataIpcQueue>()
                .insert_if(webview.label(), body, || webview.is_registered())
            else {
              return Ok(());
            };

            webview.eval(format!(
              "window.__TAURI_INTERNALS__.invoke('{FETCH_CHANNEL_DATA_COMMAND}', null, {{ headers: {{ '{CHANNEL_ID_HEADER_NAME}': '{data_id}' }} }}).then((response) => window.__TAURI_INTERNALS__.runCallback({callback_id}, {{ message: response, index: {current_index} }})).catch(console.error)",
            ))?;
          }
        }

        Ok(())
      }),
      Some(Box::new(move || {
        let current_index = counter_clone.load(Ordering::Relaxed);
        let _ = webview_clone.eval(format_raw_js(
          callback_id,
          format!("{{ end: true, index: {current_index} }}"),
        ));
      })),
    )
  }
}

impl<'de> Deserialize<'de> for JavaScriptChannelId {
  fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
  where
    D: Deserializer<'de>,
  {
    let value: String = Deserialize::deserialize(deserializer)?;
    Self::from_str(&value).map_err(|_| {
      serde::de::Error::custom(format!(
        "invalid channel value `{value}`, expected a string in the `{IPC_PAYLOAD_PREFIX}ID` format"
      ))
    })
  }
}

impl<TSend> Channel<TSend> {
  /// Creates a new channel with the given message handler.
  ///
  /// This does not involve the frontend: the closure is called with the body of every message sent
  /// through [`Channel::send`], and it is up to you to forward it. Use it to create a channel that
  /// a plugin or a mobile command expects, or to consume channel messages in Rust.
  ///
  /// To push messages to a channel that was created by the frontend, receive the [`Channel`] as a
  /// command argument (see [`CommandArg`]) or deserialize a [`JavaScriptChannelId`] and call
  /// [`JavaScriptChannelId::channel_on`] with the target [`Webview`], which wires the messages
  /// through the IPC for you.
  ///
  /// # Examples
  ///
  /// ```rust
  /// use tauri::ipc::{Channel, InvokeResponseBody};
  ///
  /// let channel = Channel::new(|message: InvokeResponseBody| {
  ///   match message {
  ///     InvokeResponseBody::Json(json) => println!("channel message: {json}"),
  ///     InvokeResponseBody::Raw(bytes) => println!("channel message: {} bytes", bytes.len()),
  ///   }
  ///   Ok(())
  /// });
  ///
  /// channel.send("hello").unwrap();
  /// ```
  pub fn new<F: Fn(InvokeResponseBody) -> crate::Result<()> + Send + Sync + 'static>(
    on_message: F,
  ) -> Self {
    Self::new_with_id(
      CHANNEL_COUNTER.fetch_add(1, Ordering::Relaxed),
      Box::new(on_message),
      None,
    )
  }

  fn new_with_id(id: u32, on_message: OnMessageFn, on_drop: OnDropFn) -> Self {
    #[allow(clippy::let_and_return)]
    let channel = Self {
      inner: Arc::new(ChannelInner {
        id,
        on_message,
        on_drop,
      }),
      phantom: Default::default(),
    };

    #[cfg(mobile)]
    crate::plugin::mobile::register_channel(Channel {
      inner: channel.inner.clone(),
      phantom: Default::default(),
    });

    channel
  }

  // This is used from the IPC handler
  pub(crate) fn from_callback_fn<R: Runtime>(webview: Webview<R>, callback: CallbackFn) -> Self {
    let callback_id = callback.0;
    Channel::new_with_id(
      callback_id,
      Box::new(move |body| {
        match body {
          // Don't go through the fetch process if the payload is small
          InvokeResponseBody::Json(json_string)
            if json_string.len() < MAX_JSON_DIRECT_EXECUTE_THRESHOLD =>
          {
            webview.eval(format_raw_js(callback_id, json_string))?;
          }
          InvokeResponseBody::Raw(bytes) if bytes.len() < MAX_RAW_DIRECT_EXECUTE_THRESHOLD => {
            let bytes_as_json_array = serde_json::to_string(&bytes)?;
            webview.eval(format_raw_js(
              callback_id,
              format!("new Uint8Array({bytes_as_json_array}).buffer"),
            ))?;
          }
          // use the fetch API to speed up larger response payloads
          _ => {
            // the webview was closed (or replaced by a new one with the same label),
            // so nothing would ever fetch this data
            let Some(data_id) =
              webview
                .state::<ChannelDataIpcQueue>()
                .insert_if(webview.label(), body, || webview.is_registered())
            else {
              return Ok(());
            };

            webview.eval(format!(
              "window.__TAURI_INTERNALS__.invoke('{FETCH_CHANNEL_DATA_COMMAND}', null, {{ headers: {{ '{CHANNEL_ID_HEADER_NAME}': '{data_id}' }} }}).then((response) => window.__TAURI_INTERNALS__.runCallback({callback_id}, response)).catch(console.error)",
            ))?;
          }
        }

        Ok(())
      }),
      None,
    )
  }

  /// The channel identifier.
  pub fn id(&self) -> u32 {
    self.inner.id
  }

  /// Sends the given data through the channel.
  pub fn send(&self, data: TSend) -> crate::Result<()>
  where
    TSend: IpcResponse,
  {
    (self.inner.on_message)(data.body()?)
  }
}

impl<'de, R: Runtime, TSend> CommandArg<'de, R> for Channel<TSend> {
  /// Grabs the [`Webview`] from the [`CommandItem`] and returns the associated [`Channel`].
  fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
    let name = command.name;
    let arg = command.key;
    let webview = command.message.webview();
    let value: String =
      Deserialize::deserialize(command).map_err(|e| crate::Error::InvalidArgs(name, arg, e))?;
    JavaScriptChannelId::from_str(&value)
      .map(|id| id.channel_on(webview))
      .map_err(|_| {
        InvokeError::from(format!(
	        "invalid channel value `{value}`, expected a string in the `{IPC_PAYLOAD_PREFIX}ID` format"
	      ))
      })
  }
}

#[command(root = "crate")]
fn fetch<R: Runtime>(
  webview: Webview<R>,
  request: Request<'_>,
  cache: State<'_, ChannelDataIpcQueue>,
) -> Result<Response, &'static str> {
  if let Some(id) = request
    .headers()
    .get(CHANNEL_ID_HEADER_NAME)
    .and_then(|v| v.to_str().ok())
    .and_then(|id| id.parse().ok())
  {
    if let Some(data) = cache.remove(webview.label(), id) {
      Ok(Response::new(data))
    } else {
      Err("data not found")
    }
  } else {
    Err("missing channel id header")
  }
}

pub fn plugin<R: Runtime>() -> TauriPlugin<R> {
  PluginBuilder::new(CHANNEL_PLUGIN_NAME)
    .invoke_handler(crate::generate_handler![
      #![plugin(__TAURI_CHANNEL__)]
      fetch
    ])
    .build()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn json_body(s: &str) -> InvokeResponseBody {
    InvokeResponseBody::Json(s.to_string())
  }

  #[test]
  fn direct_messages_preserve_payload_and_index() {
    let app = crate::test::mock_app();
    let window = crate::WebviewWindowBuilder::new(&app, "main", crate::WebviewUrl::default())
      .build()
      .unwrap();
    let channel = JavaScriptChannelId::from_str("__CHANNEL__:73")
      .unwrap()
      .channel_on::<_, InvokeResponseBody>(window.webview.clone());
    let dispatcher = &window.webview.webview.dispatcher;
    let script = || dispatcher.last_evaluated_script().unwrap();
    channel.send(json_body(r#"{"text":"café\"\\\n"}"#)).unwrap();
    assert_eq!(
      script(),
      r#"window.__TAURI_INTERNALS__.runCallback(73, { message: {"text":"café\"\\\n"}, index: 0 })"#
    );
    channel.send(InvokeResponseBody::Raw(vec![0, 255])).unwrap();
    assert_eq!(
      script(),
      "window.__TAURI_INTERNALS__.runCallback(73, { message: new Uint8Array([0,255]).buffer, index: 1 })"
    );
    // The mobile plugin registry keeps another reference to the channel.
    #[cfg(desktop)]
    {
      drop(channel);
      assert_eq!(
        script(),
        "window.__TAURI_INTERNALS__.runCallback(73, { end: true, index: 2 })"
      );
    }
  }

  #[test]
  fn queue_entries_are_scoped_to_the_owning_webview() {
    let queue = ChannelDataIpcQueue::default();
    let id = queue.insert("main", json_body("{}"));

    // foreign webviews cannot fetch the entry
    assert!(queue.remove("settings", id).is_none());
    // the owner can, once
    assert!(queue.remove("main", id).is_some());
    assert!(queue.remove("main", id).is_none());
  }

  #[test]
  fn ids_are_scoped_per_webview() {
    let queue = ChannelDataIpcQueue::default();
    let a = queue.insert("a", json_body("1"));
    let b = queue.insert("b", json_body("2"));

    // each webview has its own id sequence, so the same id exists twice
    // without the entries being visible across webviews
    assert_eq!(a, b);
    assert!(queue.remove("b", a).is_some());
    assert!(queue.remove("a", a).is_some());
  }

  #[test]
  fn purge_removes_only_the_closed_webview_entries() {
    let queue = ChannelDataIpcQueue::default();
    let a = queue.insert("a", json_body("1"));
    let b = queue.insert("b", json_body("2"));

    queue.remove_webview_entries("a");

    assert!(queue.remove("a", a).is_none());
    assert!(queue.remove("b", b).is_some());
  }

  #[test]
  fn insert_is_skipped_for_dead_webviews() {
    let queue = ChannelDataIpcQueue::default();
    assert!(queue.insert_if("a", json_body("1"), || false).is_none());
    assert!(queue.0.lock().unwrap().is_empty());
  }

  #[test]
  fn channel_data_is_not_queued_after_the_webview_closes() {
    use crate::test::{mock_builder, mock_context, noop_assets};

    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    let queue = app.state::<ChannelDataIpcQueue>().inner().clone();
    let queued = |label: &str| {
      queue
        .0
        .lock()
        .unwrap()
        .get(label)
        .map_or(0, |q| q.entries.len())
    };
    let large = || InvokeResponseBody::Raw(vec![0; MAX_RAW_DIRECT_EXECUTE_THRESHOLD]);
    let open = || {
      crate::WebviewWindowBuilder::new(&app, "main", crate::WebviewUrl::default())
        .build()
        .unwrap()
    };
    let channel_on = |window: &crate::WebviewWindow<_>| {
      JavaScriptChannelId::from_str("__CHANNEL__:1")
        .unwrap()
        .channel_on::<_, InvokeResponseBody>(window.webview.clone())
    };

    let old_channel = channel_on(&open());
    old_channel.send(large()).unwrap();
    assert_eq!(queued("main"), 1);

    app.handle().manager.on_window_close("main");
    assert_eq!(queued("main"), 0);
    old_channel.send(large()).unwrap();
    assert_eq!(queued("main"), 0);

    // a new webview reusing the label does not receive the old channel's data
    let new_channel = channel_on(&open());
    old_channel.send(large()).unwrap();
    assert_eq!(queued("main"), 0);
    new_channel.send(large()).unwrap();
    assert_eq!(queued("main"), 1);
  }
}
