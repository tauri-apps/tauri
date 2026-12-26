// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Tray icon types and utilities.

pub(crate) mod plugin;

use crate::app::GlobalMenuEventListener;
use crate::menu::ContextMenu;
use crate::menu::MenuEvent;
use crate::menu::NativeIcon;
use crate::resources::Resource;
use crate::{AppHandle, Manager, PhysicalPosition, Rect, Runtime, image::Image};
use crate::{ResourceId, UnsafeSend};
use serde::Serialize;
use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::{Arc, Mutex};
pub use tray_icon::TrayIconId;

/// Describes the mouse button state.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum MouseButtonState {
  /// Mouse button pressed.
  #[default]
  Up,
  /// Mouse button released.
  Down,
}

impl From<tray_icon::MouseButtonState> for MouseButtonState {
  fn from(value: tray_icon::MouseButtonState) -> Self {
    match value {
      tray_icon::MouseButtonState::Up => MouseButtonState::Up,
      tray_icon::MouseButtonState::Down => MouseButtonState::Down,
    }
  }
}

/// Describes which mouse button triggered the event..
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Default)]
pub enum MouseButton {
  /// Left mouse button.
  #[default]
  Left,
  /// Right mouse button.
  Right,
  /// Middle mouse button.
  Middle,
}

impl From<tray_icon::MouseButton> for MouseButton {
  fn from(value: tray_icon::MouseButton) -> Self {
    match value {
      tray_icon::MouseButton::Left => MouseButton::Left,
      tray_icon::MouseButton::Right => MouseButton::Right,
      tray_icon::MouseButton::Middle => MouseButton::Middle,
    }
  }
}

/// Describes a tray icon event.
///
/// ## Platform-specific:
///
/// - **Linux**: Unsupported by default. The event is not emitted even though the icon is shown
///   and will still show a context menu on right click.
///   With the `linux-ksni` feature, [`TrayIconEvent::Click`] is emitted for left and middle clicks
///   (only with [`MouseButtonState::Up`]). Right click shows the context menu and is not reported.
///   All other events are unsupported.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum TrayIconEvent {
  /// A click happened on the tray icon.
  #[serde(rename_all = "camelCase")]
  Click {
    /// Id of the tray icon which triggered this event.
    id: TrayIconId,
    /// Physical Position of this event.
    position: PhysicalPosition<f64>,
    /// Position and size of the tray icon.
    rect: Rect,
    /// Mouse button that triggered this event.
    button: MouseButton,
    /// Mouse button state when this event was triggered.
    button_state: MouseButtonState,
  },
  /// A double click happened on the tray icon. **Windows Only**
  DoubleClick {
    /// Id of the tray icon which triggered this event.
    id: TrayIconId,
    /// Physical Position of this event.
    position: PhysicalPosition<f64>,
    /// Position and size of the tray icon.
    rect: Rect,
    /// Mouse button that triggered this event.
    button: MouseButton,
  },
  /// The mouse entered the tray icon region.
  Enter {
    /// Id of the tray icon which triggered this event.
    id: TrayIconId,
    /// Physical Position of this event.
    position: PhysicalPosition<f64>,
    /// Position and size of the tray icon.
    rect: Rect,
  },
  /// The mouse moved over the tray icon region.
  Move {
    /// Id of the tray icon which triggered this event.
    id: TrayIconId,
    /// Physical Position of this event.
    position: PhysicalPosition<f64>,
    /// Position and size of the tray icon.
    rect: Rect,
  },
  /// The mouse left the tray icon region.
  Leave {
    /// Id of the tray icon which triggered this event.
    id: TrayIconId,
    /// Physical Position of this event.
    position: PhysicalPosition<f64>,
    /// Position and size of the tray icon.
    rect: Rect,
  },
}

impl TrayIconEvent {
  /// Get the id of the tray icon that triggered this event.
  pub fn id(&self) -> &TrayIconId {
    match self {
      TrayIconEvent::Click { id, .. } => id,
      TrayIconEvent::DoubleClick { id, .. } => id,
      TrayIconEvent::Enter { id, .. } => id,
      TrayIconEvent::Move { id, .. } => id,
      TrayIconEvent::Leave { id, .. } => id,
    }
  }
}

/// Sets the XDG activation token GDK uses the next time a window asks for focus.
///
/// GTK 3 on Wayland focuses a window with the display's startup notification id when one is
/// set. Without it GTK requests a token for its own last input serial, which compositors refuse
/// when the input went to the tray (the panel) instead, so the window is not raised.
/// Does nothing on X11.
#[cfg(any(
  target_os = "linux",
  target_os = "dragonfly",
  target_os = "freebsd",
  target_os = "netbsd",
  target_os = "openbsd"
))]
pub(crate) fn set_wayland_activation_token(token: &str) {
  use gtk::glib::{Type, object::ObjectType, prelude::ObjectExt, translate::from_glib};

  let Some(display) = gtk::gdk::Display::default() else {
    return;
  };
  // SAFETY: `gdk_wayland_display_get_type` only registers and returns the GType.
  let wayland_display_type: Type =
    unsafe { from_glib(gdk_wayland_sys::gdk_wayland_display_get_type()) };
  if !display.type_().is_a(wayland_display_type) {
    return;
  }
  let Ok(token) = std::ffi::CString::new(token) else {
    return;
  };
  // SAFETY: `display` is a `GdkWaylandDisplay` (checked above) and GDK copies the string.
  unsafe {
    gdk_wayland_sys::gdk_wayland_display_set_startup_notification_id(
      display.as_ptr().cast(),
      token.as_ptr(),
    );
  }
}

impl From<tray_icon::TrayIconEvent> for TrayIconEvent {
  fn from(value: tray_icon::TrayIconEvent) -> Self {
    match value {
      tray_icon::TrayIconEvent::Click {
        id,
        position,
        rect,
        button,
        button_state,
        ..
      } => TrayIconEvent::Click {
        id,
        position,
        rect: Rect {
          position: rect.position.into(),
          size: rect.size.into(),
        },
        button: button.into(),
        button_state: button_state.into(),
      },
      tray_icon::TrayIconEvent::DoubleClick {
        id,
        position,
        rect,
        button,
      } => TrayIconEvent::DoubleClick {
        id,
        position,
        rect: Rect {
          position: rect.position.into(),
          size: rect.size.into(),
        },
        button: button.into(),
      },
      tray_icon::TrayIconEvent::Enter { id, position, rect } => TrayIconEvent::Enter {
        id,
        position,
        rect: Rect {
          position: rect.position.into(),
          size: rect.size.into(),
        },
      },
      tray_icon::TrayIconEvent::Move { id, position, rect } => TrayIconEvent::Move {
        id,
        position,
        rect: Rect {
          position: rect.position.into(),
          size: rect.size.into(),
        },
      },
      tray_icon::TrayIconEvent::Leave { id, position, rect } => TrayIconEvent::Leave {
        id,
        position,
        rect: Rect {
          position: rect.position.into(),
          size: rect.size.into(),
        },
      },
      _ => todo!(),
    }
  }
}

/// [`TrayIcon`] builder struct and associated methods.
#[derive(Default)]
pub struct TrayIconBuilder<R: Runtime> {
  on_menu_event: Option<GlobalMenuEventListener<AppHandle<R>>>,
  on_tray_icon_event: Option<Arc<TrayIconEventListener<R>>>,
  inner: tray_icon::TrayIconBuilder,
}

impl<R: Runtime> TrayIconBuilder<R> {
  /// Creates a new tray icon builder.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Sometimes the icon won't be visible unless a menu is set.
  ///   Setting an empty [`Menu`](crate::menu::Menu) is enough.
  pub fn new() -> Self {
    Self {
      inner: tray_icon::TrayIconBuilder::new(),
      on_menu_event: None,
      on_tray_icon_event: None,
    }
  }

  /// Creates a new tray icon builder with the specified id.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Sometimes the icon won't be visible unless a menu is set.
  ///   Setting an empty [`Menu`](crate::menu::Menu) is enough.
  pub fn with_id<I: Into<TrayIconId>>(id: I) -> Self {
    let mut builder = Self::new();
    builder.inner = builder.inner.with_id(id);
    builder
  }

  /// Set the a menu for this tray icon.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux**: once a menu is set, it cannot be removed or replaced but you can change its content.
  pub fn menu<M: ContextMenu>(mut self, menu: &M) -> Self {
    self.inner = self.inner.with_menu(menu.inner_context_owned());
    self
  }

  /// Set an icon for this tray icon.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Sometimes the icon won't be visible unless a menu is set.
  ///   Setting an empty [`Menu`](crate::menu::Menu) is enough.
  pub fn icon(mut self, icon: Image<'_>) -> Self {
    let icon = icon.try_into().ok();
    if let Some(icon) = icon {
      self.inner = self.inner.with_icon(icon);
    }
    self
  }

  /// Set an icon for this tray icon and draw it as a [template](https://developer.apple.com/documentation/appkit/nsimage/1520017-template?language=objc).
  ///
  /// A template image is drawn using only its alpha channel, so the system recolours it to match
  /// the menu bar in light and dark mode. [`TrayIconBuilder::icon`] uses the icon as-is instead.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux/Windows:** Same as [`TrayIconBuilder::icon`], as only macOS has template images.
  pub fn icon_templated(mut self, icon: Image<'_>) -> Self {
    let icon = icon.try_into().ok();
    if let Some(icon) = icon {
      #[cfg(target_os = "macos")]
      {
        self.inner = self.inner.with_icon_templated(icon);
      }
      #[cfg(not(target_os = "macos"))]
      {
        self.inner = self.inner.with_icon(icon);
      }
    }
    self
  }

  /// Set a platform-native icon for this tray icon.
  ///
  /// Note that this overrides any icon set with [`TrayIconBuilder::icon`] or
  /// [`TrayIconBuilder::icon_templated`].
  ///
  /// See [`TrayIcon::set_native_icon`] for the platform-specific behavior.
  pub fn native_icon(mut self, icon: NativeIcon) -> Self {
    self.inner = self.inner.with_native_icon(icon.into());
    self
  }

  /// Set a tooltip for this tray icon.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Unsupported, unless the `linux-ksni` feature is enabled.
  pub fn tooltip<S: AsRef<str>>(mut self, s: S) -> Self {
    self.inner = self.inner.with_tooltip(s);
    self
  }

  /// Set the tray icon title.
  ///
  /// ## Platform-specific
  ///
  /// - **Linux:** The title will not be shown unless there is an icon
  ///   as well.  The title is useful for numerical and other frequently
  ///   updated information.  In general, it shouldn't be shown unless a
  ///   user requests it as it can take up a significant amount of space
  ///   on the user's panel.  This may not be shown in all visualizations.
  /// - **Windows:** Unsupported.
  pub fn title<S: AsRef<str>>(mut self, title: S) -> Self {
    self.inner = self.inner.with_title(title);
    self
  }

  /// Set tray icon temp dir path. **Linux only**.
  ///
  /// On Linux, we need to write the icon to the disk and usually it will
  /// be `$XDG_RUNTIME_DIR/tray-icon` or `$TEMP/tray-icon`.
  /// This has no effect when the `linux-ksni` feature is enabled.
  pub fn temp_dir_path<P: AsRef<Path>>(mut self, s: P) -> Self {
    self.inner = self.inner.with_temp_dir_path(s);
    self
  }

  /// Set a stable key for this tray icon's saved position in the menu bar. **macOS only**.
  ///
  /// macOS restores where the user <kbd>Cmd</kbd>+dragged a tray icon on the next launch
  /// either way, keyed by the order in which the app created its tray icons (`Item-0`,
  /// `Item-1`, and so on) when no name is given. Set one when that numbering isn't stable
  /// from launch to launch, as in an app that creates several tray icons or creates one
  /// conditionally, so that two icons don't come back holding each other's positions.
  ///
  /// Use one fixed string per tray icon, typically a reverse-DNS identifier such as
  /// `"com.example.app.tray"`. The position is saved under that name, so changing it
  /// abandons the position saved under the old one.
  pub fn autosave_name<S: AsRef<str>>(mut self, name: S) -> Self {
    self.inner = self.inner.with_autosave_name(name);
    self
  }

  /// Use the icon as a [template](https://developer.apple.com/documentation/appkit/nsimage/1520017-template?language=objc). **macOS only**.
  // TODO: Remove in v3
  #[deprecated(
    since = "2.13.0",
    note = "Use `TrayIconBuilder::icon_templated` instead, which takes the icon to draw as a template."
  )]
  pub fn icon_as_template(mut self, is_template: bool) -> Self {
    #[allow(deprecated)]
    {
      self.inner = self.inner.with_icon_as_template(is_template);
    }
    self
  }

  /// Whether to show the tray menu on left click or not, default is `true`.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Unsupported.
  #[deprecated(
    since = "2.2.0",
    note = "Use `TrayIconBuilder::show_menu_on_left_click` instead."
  )]
  pub fn menu_on_left_click(mut self, enable: bool) -> Self {
    self.inner = self.inner.with_menu_on_left_click(enable);
    self
  }

  /// Whether to show the tray menu on left click or not, default is `true`.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Unsupported.
  pub fn show_menu_on_left_click(mut self, enable: bool) -> Self {
    self.inner = self.inner.with_menu_on_left_click(enable);
    self
  }

  /// Whether to show the tray menu on right click or not, default is `true`.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Unsupported.
  pub fn show_menu_on_right_click(mut self, enable: bool) -> Self {
    self.inner = self.inner.with_menu_on_right_click(enable);
    self
  }

  /// Set a global handler for menu events.
  ///
  /// This handler is not specific to this tray icon.
  /// It receives each menu event of the application.
  /// This includes the events of the app menu, the window menus, and the menus of all tray icons.
  ///
  /// This method operates the same as [`Builder::on_menu_event`](crate::Builder::on_menu_event).
  /// If you register the same handler here and on the [`Builder`](crate::Builder),
  /// the handler runs two times for each menu event.
  ///
  /// To handle only the events of this tray menu, compare [`MenuEvent::id`] with the IDs of the items in this menu.
  pub fn on_menu_event<F: Fn(&AppHandle<R>, MenuEvent) + Sync + Send + 'static>(
    mut self,
    f: F,
  ) -> Self {
    self.on_menu_event.replace(Box::new(f));
    self
  }

  /// Set a handler for this tray icon events.
  pub fn on_tray_icon_event<F: Fn(&TrayIcon<R>, TrayIconEvent) + Sync + Send + 'static>(
    mut self,
    f: F,
  ) -> Self {
    self.on_tray_icon_event = Some(Arc::new(f));
    self
  }

  /// Access the unique id that will be assigned to the tray icon
  /// this builder will create.
  pub fn id(&self) -> &TrayIconId {
    self.inner.id()
  }

  pub(crate) fn build_inner(
    self,
    app_handle: &AppHandle<R>,
  ) -> crate::Result<(TrayIcon<R>, ResourceId)> {
    let id = self.id().clone();

    // SAFETY:
    // the menu within this builder was created on main thread
    // and will be accessed on the main thread
    let unsafe_builder = UnsafeSend(self.inner);

    let unsafe_tray = app_handle.run_on_main_thread_blocking(move || {
      // SAFETY: will only be accessed on main thread
      unsafe_builder.take().build().map(UnsafeSend)
    })??;

    let icon = TrayIcon(Arc::new(TrayIconInner {
      id,
      inner: ManuallyDrop::new(unsafe_tray.take()),
      app_handle: app_handle.clone(),
      event_listener: Mutex::new(self.on_tray_icon_event),
    }));

    let rid = icon.register(&icon.0.app_handle, self.on_menu_event);

    Ok((icon, rid))
  }

  /// Builds and adds a new [`TrayIcon`] to the system tray.
  pub fn build<M: Manager<R>>(self, manager: &M) -> crate::Result<TrayIcon<R>> {
    let (icon, _rid) = self.build_inner(manager.app_handle())?;
    Ok(icon)
  }
}

type TrayIconEventListener<R> = dyn Fn(&TrayIcon<R>, TrayIconEvent) + Send + Sync + 'static;

struct TrayIconInner<R: Runtime> {
  id: TrayIconId,
  // SAFETY: we only call `ManuallyDrop::take` in [`Self::drop`] to drop it on main thread
  inner: ManuallyDrop<tray_icon::TrayIcon>,
  app_handle: AppHandle<R>,
  event_listener: Mutex<Option<Arc<TrayIconEventListener<R>>>>,
}

impl<R: Runtime> Drop for TrayIconInner<R> {
  fn drop(&mut self) {
    // SAFETY: `inner` is never used again after this
    let inner = unsafe { ManuallyDrop::take(&mut self.inner) };
    // SAFETY: inner was created on main thread and is being dropped on main thread
    let inner = UnsafeSend(inner);
    // Do not wait for the main thread here: the last reference is usually dropped
    // while a lock is held (e.g. the resources table), and blocking on the main thread
    // there can deadlock. `AppHandle::cleanup_before_exit` waits for pending drops instead.
    //
    // If the event loop is gone the closure, and the tray icon, is dropped on this thread.
    let _ = self.app_handle.run_on_main_thread(move || {
      drop(inner.take());
    });
  }
}

/// # Safety
///
/// We make sure it always runs on the main thread.
unsafe impl<R: Runtime> Sync for TrayIconInner<R> {}
unsafe impl<R: Runtime> Send for TrayIconInner<R> {}

/// Tray icon struct and associated methods.
///
/// This type is reference-counted and the icon is removed when the last instance is dropped.
///
/// See [`TrayIconBuilder`] to construct this type.
#[tauri_macros::default_runtime(crate::Wry, wry)]
pub struct TrayIcon<R: Runtime>(Arc<TrayIconInner<R>>);

impl<R: Runtime> Clone for TrayIcon<R> {
  fn clone(&self) -> Self {
    Self(self.0.clone())
  }
}

impl<R: Runtime> TrayIcon<R> {
  fn register(
    &self,
    app_handle: &AppHandle<R>,
    on_menu_event: Option<GlobalMenuEventListener<AppHandle<R>>>,
  ) -> ResourceId {
    if let Some(handler) = on_menu_event {
      app_handle
        .manager
        .menu
        .global_event_listeners
        .lock()
        .unwrap()
        .push(handler);
    }

    let rid = app_handle.resources_table().add(self.clone());
    app_handle
      .manager
      .tray
      .icons
      .lock()
      .unwrap()
      .push((self.id().clone(), rid));
    rid
  }

  /// The application handle associated with this type.
  pub fn app_handle(&self) -> &AppHandle<R> {
    &self.0.app_handle
  }

  // TODO: Mark as public and remove `with_inner_tray_icon` in v3
  /// Do something with the inner [`tray_icon::TrayIcon`] on main thread
  ///
  /// Note that `tray-icon` crate may be updated in minor releases of Tauri.
  /// Therefore, it’s recommended to pin Tauri to at least a minor version when you’re using `with_inner_blocking`.
  ///
  /// # Example
  ///
  /// ```rust,ignore
  /// # use tauri::tray::TrayIcon;
  /// # use tauri::test::MockRuntime;
  /// # fn main() {
  /// # let tray_icon: TrayIcon<MockRuntime> = todo!();
  /// tray_icon.with_inner_blocking(|inner| {
  ///   // interact with the inner tray icon here
  /// });
  /// # }
  /// ```
  fn with_inner_blocking<F, T>(&self, f: F) -> crate::Result<T>
  where
    F: FnOnce(&tray_icon::TrayIcon) -> T + Send + 'static,
    T: Send + 'static,
  {
    let self_ = self.clone();
    let app = self.app_handle();
    app.run_on_main_thread_blocking(move || {
      // move the whole `TrayIcon` into the closure so the non-Send `inner` field
      // is only accessed on the main thread
      let self_ = self_;
      f(&self_.0.inner)
    })
  }

  /// Register a global handler for menu events.
  ///
  /// This handler is not specific to this tray icon.
  /// It receives each menu event of the application.
  /// This includes the events of the app menu, the window menus, and the menus of all tray icons.
  ///
  /// This method operates the same as [`AppHandle::on_menu_event`].
  /// If you register the same handler here and on the [`Builder`](crate::Builder) or the [`AppHandle`],
  /// the handler runs two times for each menu event.
  ///
  /// To handle only the events of this tray menu, compare [`MenuEvent::id`] with the IDs of the items in this menu.
  pub fn on_menu_event<F: Fn(&AppHandle<R>, MenuEvent) + Sync + Send + 'static>(&self, f: F) {
    self
      .0
      .app_handle
      .manager
      .menu
      .global_event_listeners
      .lock()
      .unwrap()
      .push(Box::new(f));
  }

  /// Register a handler for this tray icon events.
  pub fn on_tray_icon_event<F: Fn(&TrayIcon<R>, TrayIconEvent) + Sync + Send + 'static>(
    &self,
    f: F,
  ) {
    self.0.event_listener.lock().unwrap().replace(Arc::new(f));
  }

  pub(crate) fn dispatch_event(&self, event: TrayIconEvent) {
    let listener = self.0.event_listener.lock().unwrap().clone();
    if let Some(listener) = listener {
      listener(self, event);
    }
  }

  /// Returns the id associated with this tray icon.
  pub fn id(&self) -> &TrayIconId {
    &self.0.id
  }

  /// Sets a new tray icon. If `None` is provided, it will remove the icon.
  pub fn set_icon(&self, icon: Option<Image<'_>>) -> crate::Result<()> {
    let icon = match icon {
      Some(i) => Some(i.try_into()?),
      None => None,
    };
    self
      .with_inner_blocking(move |inner| inner.set_icon(icon))?
      .map_err(Into::into)
  }

  /// Sets a new tray menu.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux**: once a menu is set it cannot be removed so `None` has no effect
  pub fn set_menu<M: ContextMenu + 'static>(&self, menu: Option<M>) -> crate::Result<()> {
    self.with_inner_blocking(move |inner| inner.set_menu(menu.map(|m| m.inner_context_owned())))
  }

  /// Sets the tooltip for this tray icon.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Unsupported, unless the `linux-ksni` feature is enabled.
  pub fn set_tooltip<S: AsRef<str>>(&self, tooltip: Option<S>) -> crate::Result<()> {
    let s = tooltip.map(|s| s.as_ref().to_string());
    self
      .with_inner_blocking(move |inner| inner.set_tooltip(s))?
      .map_err(Into::into)
  }

  /// Sets the title for this tray icon.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** The title will not be shown unless there is an icon
  ///   as well.  The title is useful for numerical and other frequently
  ///   updated information.  In general, it shouldn't be shown unless a
  ///   user requests it as it can take up a significant amount of space
  ///   on the user's panel.  This may not be shown in all visualizations.
  /// - **Windows:** Unsupported
  pub fn set_title<S: AsRef<str>>(&self, title: Option<S>) -> crate::Result<()> {
    let s = title.map(|s| s.as_ref().to_string());
    self.with_inner_blocking(move |inner| inner.set_title(s))
  }

  /// Show or hide this tray icon.
  pub fn set_visible(&self, visible: bool) -> crate::Result<()> {
    self
      .with_inner_blocking(move |inner| inner.set_visible(visible))?
      .map_err(Into::into)
  }

  /// Sets the tray icon temp dir path. **Linux only**.
  ///
  /// On Linux, we need to write the icon to the disk and usually it will
  /// be `$XDG_RUNTIME_DIR/tray-icon` or `$TEMP/tray-icon`.
  /// This has no effect when the `linux-ksni` feature is enabled.
  pub fn set_temp_dir_path<P: AsRef<Path>>(&self, path: Option<P>) -> crate::Result<()> {
    #[allow(unused)]
    let p = path.map(|p| p.as_ref().to_path_buf());
    #[cfg(target_os = "linux")]
    self.with_inner_blocking(move |inner| inner.set_temp_dir_path(p))?;
    Ok(())
  }

  /// Sets a new tray icon, or removes it, and draws it as a [template](https://developer.apple.com/documentation/appkit/nsimage/1520017-template?language=objc).
  ///
  /// A template image is drawn using only its alpha channel, so the system recolours it to match
  /// the menu bar in light and dark mode. [`TrayIcon::set_icon`] draws the icon as-is instead.
  ///
  /// Note that you may need the `image-ico` or `image-png` Cargo features to use this API.
  /// To enable it, change your Cargo.toml file:
  ///
  /// ```toml
  /// [dependencies]
  /// tauri = { version = "...", features = ["...", "image-png"] }
  /// ```
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux/Windows:** Same as [`TrayIcon::set_icon`], as only macOS has template images.
  pub fn set_icon_templated(&self, icon: Option<Image<'_>>) -> crate::Result<()> {
    #[cfg(target_os = "macos")]
    {
      let tray_icon = match icon {
        Some(i) => Some(i.try_into()?),
        None => None,
      };
      self.with_inner_blocking(move |inner| inner.set_icon_templated(tray_icon))??;
    }
    #[cfg(not(target_os = "macos"))]
    {
      self.set_icon(icon)?;
    }
    Ok(())
  }

  /// Whether the current tray icon is drawn as a [template](https://developer.apple.com/documentation/appkit/nsimage/1520017-template?language=objc).
  ///
  /// See [`TrayIcon::set_icon_templated`]. An icon set with [`TrayIcon::set_native_icon`] reports
  /// `false`, as the system flags those itself.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux/Windows:** Always `false`, as only macOS has template images.
  pub fn icon_is_template(&self) -> crate::Result<bool> {
    #[cfg(target_os = "macos")]
    return self.with_inner_blocking(|inner| inner.icon_is_template());
    #[allow(unreachable_code)]
    Ok(false)
  }

  /// Sets a new tray icon from a platform-native icon. If `None` is provided, it will remove the icon.
  ///
  /// Note that this overrides any icon set with [`TrayIcon::set_icon`].
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Known variants map to freedesktop icon names, so the icon is resolved by the
  ///   desktop icon theme and follows its light and dark variants.
  /// - **macOS:** Known variants map to AppKit image names.
  /// - **Windows:** Known variants map to stock shell icons where an equivalent exists, and an
  ///   error is returned otherwise.
  pub fn set_native_icon(&self, icon: Option<NativeIcon>) -> crate::Result<()> {
    let icon = icon.map(Into::into);
    self
      .with_inner_blocking(move |inner| inner.set_native_icon(icon))?
      .map_err(Into::into)
  }

  /// Sets the current icon as a [template](https://developer.apple.com/documentation/appkit/nsimage/1520017-template?language=objc). **macOS only**.
  // TODO: Remove in v3
  #[deprecated(
    since = "2.13.0",
    note = "Use `TrayIcon::set_icon_templated` instead, which sets the icon and draws it as a template in one call."
  )]
  pub fn set_icon_as_template(&self, #[allow(unused)] is_template: bool) -> crate::Result<()> {
    #[cfg(target_os = "macos")]
    self.with_inner_blocking(move |inner| {
      #[allow(deprecated)]
      inner.set_icon_as_template(is_template)
    })?;
    Ok(())
  }

  /// Sets the tray icon and template status atomically. **macOS only**.
  ///
  /// On macOS, calling `set_icon` followed by `set_icon_as_template` causes a visible
  /// flicker as the icon is rendered twice. This method sets both atomically to prevent that.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux / Windows:** Falls back to calling `set_icon`.
  // TODO: Remove in v3
  #[deprecated(
    since = "2.13.0",
    note = "Use `TrayIcon::set_icon_templated` for a template icon, or `TrayIcon::set_icon` for a plain one."
  )]
  pub fn set_icon_with_as_template(
    &self,
    icon: Option<Image<'_>>,
    is_template: bool,
  ) -> crate::Result<()> {
    if is_template {
      self.set_icon_templated(icon)
    } else {
      self.set_icon(icon)
    }
  }

  /// Disable or enable showing the tray menu on left click.
  ///
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux**: Unsupported.
  pub fn set_show_menu_on_left_click(&self, #[allow(unused)] enable: bool) -> crate::Result<()> {
    #[cfg(any(target_os = "macos", windows))]
    self.with_inner_blocking(move |inner| inner.set_show_menu_on_left_click(enable))?;
    Ok(())
  }

  /// Disable or enable showing the tray menu on right click.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux**: Unsupported.
  pub fn set_show_menu_on_right_click(&self, #[allow(unused)] enable: bool) -> crate::Result<()> {
    #[cfg(any(target_os = "macos", windows))]
    self.with_inner_blocking(move |inner| inner.set_show_menu_on_right_click(enable))?;
    Ok(())
  }

  /// Show the tray menu at the current cursor position.
  ///
  /// Useful with [`TrayIconBuilder::show_menu_on_left_click`] and
  /// [`TrayIconBuilder::show_menu_on_right_click`] disabled, to control when the menu shows up,
  /// for instance after updating its items.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux**: Unsupported.
  pub fn show_menu(&self) -> crate::Result<()> {
    self.with_inner_blocking(|inner| inner.show_menu())
  }

  /// Get tray icon rect.
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux**: Unsupported, always returns `None`.
  pub fn rect(&self) -> crate::Result<Option<crate::Rect>> {
    self.with_inner_blocking(|inner| {
      inner.rect().map(|rect| Rect {
        position: rect.position.into(),
        size: rect.size.into(),
      })
    })
  }

  /// Do something with the inner [`tray_icon::TrayIcon`] on main thread
  ///
  /// Note that `tray-icon` crate may be updated in minor releases of Tauri.
  /// Therefore, it’s recommended to pin Tauri to at least a minor version when you’re using `with_inner_tray_icon`.
  pub fn with_inner_tray_icon<F, T>(&self, f: F) -> crate::Result<T>
  where
    F: FnOnce(&tray_icon::TrayIcon) -> T + Send + 'static,
    T: Send + 'static,
  {
    self.with_inner_blocking(f)
  }
}

impl<R: Runtime> Resource for TrayIcon<R> {
  fn close(self: std::sync::Arc<Self>) {
    let mut icons = self.0.app_handle.manager.tray.icons.lock().unwrap();
    for (i, (tray_icon_id, _rid)) in icons.iter_mut().enumerate() {
      if tray_icon_id == &self.0.id {
        icons.swap_remove(i);
        return;
      }
    }
  }
}

#[cfg(test)]
mod tests {
  #[test]
  fn tray_event_json_serialization() {
    // NOTE: if this test is ever changed, you probably need to change `TrayIconEvent` in JS as well

    use super::*;
    // The activation token is internal and must stay out of the public event.
    let event = TrayIconEvent::from(tray_icon::TrayIconEvent::Click {
      button: tray_icon::MouseButton::Left,
      button_state: tray_icon::MouseButtonState::Down,
      id: TrayIconId::new("id"),
      position: crate::PhysicalPosition::default(),
      rect: tray_icon::Rect::default(),
      activation_token: Some("test-token".into()),
    });

    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(
      value,
      serde_json::json!({
          "type": "Click",
          "button": "Left",
          "buttonState": "Down",
          "id": "id",
          "position": {
              "x": 0.0,
              "y": 0.0,
          },
          "rect": {
              "size": {
                  "Physical": {
                      "width": 0,
                      "height": 0,
                  }
              },
              "position": {
                  "Physical": {
                      "x": 0,
                      "y": 0,
                  }
              },
          }
      })
    );
  }
}
