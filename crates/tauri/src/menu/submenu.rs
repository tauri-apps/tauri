// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::sync::Arc;

use super::Submenu;
use super::{IsMenuItem, MenuItemKind, sealed::ContextMenuBase};
use crate::menu::NativeIcon;
use crate::menu::SubmenuInner;
use crate::{AppHandle, Manager, Position, Runtime, Window};
use muda::{ContextMenu, Icon as MudaIcon, MenuId};

impl<R: Runtime> super::ContextMenu for Submenu<R> {
  #[cfg(target_os = "windows")]
  fn hpopupmenu(&self) -> crate::Result<isize> {
    self.with_inner_blocking(|inner| inner.hpopupmenu())
  }

  fn popup<T: Runtime>(&self, window: Window<T>) -> crate::Result<()> {
    self.popup_inner(window, None::<Position>)
  }

  fn popup_at<T: Runtime, P: Into<Position>>(
    &self,
    window: Window<T>,
    position: P,
  ) -> crate::Result<()> {
    self.popup_inner(window, Some(position))
  }
}

impl<R: Runtime> ContextMenuBase for Submenu<R> {
  fn popup_inner<T: Runtime, P: Into<crate::Position>>(
    &self,
    window: crate::Window<T>,
    position: Option<P>,
  ) -> crate::Result<()> {
    let position = position.map(Into::into);
    self.with_inner_blocking(move |inner| {
      #[cfg(target_os = "macos")]
      if let Ok(view) = window.ns_view() {
        unsafe {
          inner.show_context_menu_for_nsview(view as _, position);
        }
      }

      #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
      ))]
      if let Ok(w) = window.gtk_window() {
        inner.show_context_menu_for_gtk_window(w.as_ref(), position);
      }

      #[cfg(windows)]
      if let Ok(hwnd) = window.hwnd() {
        unsafe {
          inner.show_context_menu_for_hwnd(hwnd.0 as _, position);
        }
      }
    })
  }

  fn inner_context(&self) -> &dyn muda::ContextMenu {
    (*self.0).as_ref()
  }

  fn inner_context_owned(&self) -> Box<dyn muda::ContextMenu> {
    Box::new((*self.0).as_ref().clone())
  }
}

impl<R: Runtime> Submenu<R> {
  /// Creates a new submenu.
  pub fn new<M: Manager<R>, S: AsRef<str>>(
    manager: &M,
    text: S,
    enabled: bool,
  ) -> crate::Result<Self> {
    let handle = manager.app_handle();
    let app_handle = handle.clone();

    let text = text.as_ref().to_owned();

    let submenu = handle.run_on_main_thread_blocking(move || {
      let submenu = muda::Submenu::new(text, enabled);
      SubmenuInner::new(app_handle, submenu)
    })?;

    Ok(Self(Arc::new(submenu)))
  }

  /// Create a new submenu with an icon.
  pub fn new_with_icon<M: Manager<R>, S: AsRef<str>>(
    manager: &M,
    text: S,
    enabled: bool,
    icon: Option<crate::image::Image<'_>>,
  ) -> crate::Result<Self> {
    let handle = manager.app_handle();
    let app_handle = handle.clone();
    let text = text.as_ref().to_owned();
    let icon: Option<MudaIcon> = match icon {
      Some(i) => Some(i.try_into()?),
      None => None,
    };
    let submenu = handle.run_on_main_thread_blocking(move || {
      let submenu = muda::Submenu::new(text, enabled);
      if icon.is_some() {
        submenu.set_icon(icon);
      }
      SubmenuInner::new(app_handle, submenu)
    })?;
    Ok(Self(Arc::new(submenu)))
  }

  /// Create a new submenu with a native icon.
  ///
  /// See [`Submenu::set_native_icon`] for the platform-specific behavior.
  pub fn new_with_native_icon<M: Manager<R>, S: AsRef<str>>(
    manager: &M,
    text: S,
    enabled: bool,
    icon: Option<NativeIcon>,
  ) -> crate::Result<Self> {
    let handle = manager.app_handle();
    let app_handle = handle.clone();
    let text = text.as_ref().to_owned();
    let submenu = handle.run_on_main_thread_blocking(move || {
      let submenu = muda::Submenu::new(text, enabled);
      if let Some(icon) = icon {
        submenu.set_native_icon(Some(icon.into()));
      }
      SubmenuInner::new(app_handle, submenu)
    })?;
    Ok(Self(Arc::new(submenu)))
  }

  /// Creates a new submenu with the specified id.
  pub fn with_id<M: Manager<R>, I: Into<MenuId>, S: AsRef<str>>(
    manager: &M,
    id: I,
    text: S,
    enabled: bool,
  ) -> crate::Result<Self> {
    let handle = manager.app_handle();
    let app_handle = handle.clone();

    let id = id.into();
    let text = text.as_ref().to_owned();

    let submenu = handle.run_on_main_thread_blocking(move || {
      let submenu = muda::Submenu::with_id(id, text, enabled);
      SubmenuInner::new(app_handle, submenu)
    })?;

    Ok(Self(Arc::new(submenu)))
  }

  /// Create a new submenu with an id and an icon.
  pub fn with_id_and_icon<M: Manager<R>, I: Into<MenuId>, S: AsRef<str>>(
    manager: &M,
    id: I,
    text: S,
    enabled: bool,
    icon: Option<crate::image::Image<'_>>,
  ) -> crate::Result<Self> {
    let handle = manager.app_handle();
    let app_handle = handle.clone();
    let id = id.into();
    let text = text.as_ref().to_owned();
    let icon: Option<MudaIcon> = match icon {
      Some(i) => Some(i.try_into()?),
      None => None,
    };
    let submenu = handle.run_on_main_thread_blocking(move || {
      let submenu = muda::Submenu::with_id(id, text, enabled);
      if icon.is_some() {
        submenu.set_icon(icon);
      }
      SubmenuInner::new(app_handle, submenu)
    })?;
    Ok(Self(Arc::new(submenu)))
  }

  /// Create a new submenu with an id and a native icon.
  ///
  /// See [`Submenu::set_native_icon`] for the platform-specific behavior.
  pub fn with_id_and_native_icon<M: Manager<R>, I: Into<MenuId>, S: AsRef<str>>(
    manager: &M,
    id: I,
    text: S,
    enabled: bool,
    icon: Option<NativeIcon>,
  ) -> crate::Result<Self> {
    let handle = manager.app_handle();
    let app_handle = handle.clone();
    let id = id.into();
    let text = text.as_ref().to_owned();
    let submenu = handle.run_on_main_thread_blocking(move || {
      let submenu = muda::Submenu::with_id(id, text, enabled);
      if let Some(icon) = icon {
        submenu.set_native_icon(Some(icon.into()));
      }
      SubmenuInner::new(app_handle, submenu)
    })?;
    Ok(Self(Arc::new(submenu)))
  }

  /// Creates a new menu with given `items`. It calls [`Submenu::new`] and [`Submenu::append_items`] internally.
  pub fn with_items<M: Manager<R>, S: AsRef<str>>(
    manager: &M,
    text: S,
    enabled: bool,
    items: &[&dyn IsMenuItem<R>],
  ) -> crate::Result<Self> {
    let menu = Self::new(manager, text, enabled)?;
    menu.append_items(items)?;
    Ok(menu)
  }

  /// Creates a new menu with the specified id and given `items`.
  /// It calls [`Submenu::new`] and [`Submenu::append_items`] internally.
  pub fn with_id_and_items<M: Manager<R>, I: Into<MenuId>, S: AsRef<str>>(
    manager: &M,
    id: I,
    text: S,
    enabled: bool,
    items: &[&dyn IsMenuItem<R>],
  ) -> crate::Result<Self> {
    let menu = Self::with_id(manager, id, text, enabled)?;
    menu.append_items(items)?;
    Ok(menu)
  }

  /// The application handle associated with this type.
  pub fn app_handle(&self) -> &AppHandle<R> {
    &self.0.app_handle
  }

  /// Returns a unique identifier associated with this submenu.
  pub fn id(&self) -> &MenuId {
    self.0.inner.id()
  }

  /// Add a menu item to the end of this submenu.
  pub fn append(&self, item: &dyn IsMenuItem<R>) -> crate::Result<()> {
    let kind = item.kind();
    let menu = self.0.clone();
    self
      .app_handle()
      .run_on_main_thread_blocking(move || {
        (*menu).as_ref().append(kind.inner().inner_muda())?;
        menu.items.lock().unwrap().push(kind);
        Ok::<_, muda::Error>(())
      })?
      .map_err(Into::into)
  }

  /// Add menu items to the end of this submenu. It calls [`Submenu::append`] in a loop internally.
  pub fn append_items(&self, items: &[&dyn IsMenuItem<R>]) -> crate::Result<()> {
    for item in items {
      self.append(*item)?
    }

    Ok(())
  }

  /// Add a menu item to the beginning of this submenu.
  pub fn prepend(&self, item: &dyn IsMenuItem<R>) -> crate::Result<()> {
    let kind = item.kind();
    let menu = self.0.clone();
    self
      .app_handle()
      .run_on_main_thread_blocking(move || {
        (*menu).as_ref().prepend(kind.inner().inner_muda())?;
        menu.items.lock().unwrap().insert(0, kind);
        Ok::<_, muda::Error>(())
      })?
      .map_err(Into::into)
  }

  /// Add menu items to the beginning of this submenu. It calls [`Submenu::insert_items`] with position of `0` internally.
  pub fn prepend_items(&self, items: &[&dyn IsMenuItem<R>]) -> crate::Result<()> {
    self.insert_items(items, 0)
  }

  /// Insert a menu item at the specified `position` in this submenu.
  pub fn insert(&self, item: &dyn IsMenuItem<R>, position: usize) -> crate::Result<()> {
    let kind = item.kind();
    let menu = self.0.clone();
    self
      .app_handle()
      .run_on_main_thread_blocking(move || {
        (*menu)
          .as_ref()
          .insert(kind.inner().inner_muda(), position)?;
        menu.items.lock().unwrap().insert(position, kind);
        Ok::<_, muda::Error>(())
      })?
      .map_err(Into::into)
  }

  /// Insert menu items at the specified `position` in this submenu.
  pub fn insert_items(&self, items: &[&dyn IsMenuItem<R>], position: usize) -> crate::Result<()> {
    for (i, item) in items.iter().enumerate() {
      self.insert(*item, position + i)?
    }

    Ok(())
  }

  /// Remove a menu item from this submenu.
  pub fn remove(&self, item: &dyn IsMenuItem<R>) -> crate::Result<()> {
    let kind = item.kind();
    let menu = self.0.clone();
    self
      .app_handle()
      .run_on_main_thread_blocking(move || {
        (*menu).as_ref().remove(kind.inner().inner_muda())?;
        menu.items.lock().unwrap().retain(|i| i.id() != kind.id());
        Ok::<_, muda::Error>(())
      })?
      .map_err(Into::into)
  }

  /// Remove the menu item at the specified position from this submenu and returns it.
  pub fn remove_at(&self, position: usize) -> crate::Result<Option<MenuItemKind<R>>> {
    let menu = self.0.clone();
    self.app_handle().run_on_main_thread_blocking(move || {
      (*menu).as_ref().remove_at(position)?;
      Some(menu.items.lock().unwrap().remove(position))
    })
  }

  /// Retrieves the menu item matching the given identifier.
  pub fn get<'a, I>(&self, id: &'a I) -> Option<MenuItemKind<R>>
  where
    I: ?Sized,
    MenuId: PartialEq<&'a I>,
  {
    self
      .0
      .items
      .lock()
      .unwrap()
      .iter()
      .find(|i| i.id() == &id)
      .cloned()
  }

  /// Returns a list of menu items that has been added to this submenu.
  pub fn items(&self) -> crate::Result<Vec<MenuItemKind<R>>> {
    Ok(self.0.items.lock().unwrap().clone())
  }

  /// Get the text for this submenu.
  pub fn text(&self) -> crate::Result<String> {
    self.with_inner_blocking(|inner| inner.text())
  }

  /// Set the text for this submenu. `text` could optionally contain
  /// an `&` before a character to assign this character as the mnemonic
  /// for this submenu. To display a `&` without assigning a mnemonic, use `&&`.
  pub fn set_text<S: AsRef<str>>(&self, text: S) -> crate::Result<()> {
    let text = text.as_ref().to_string();
    self.with_inner_blocking(move |inner| inner.set_text(text))
  }

  /// Get whether this submenu is enabled or not.
  pub fn is_enabled(&self) -> crate::Result<bool> {
    self.with_inner_blocking(|inner| inner.is_enabled())
  }

  /// Enable or disable this submenu.
  pub fn set_enabled(&self, enabled: bool) -> crate::Result<()> {
    self.with_inner_blocking(move |inner| inner.set_enabled(enabled))
  }

  /// Set this submenu as the Window menu for the application on macOS.
  ///
  /// This will cause macOS to automatically add window-switching items and
  /// certain other items to the menu.
  ///
  /// This must be called after the menu containing this submenu has been set as
  /// the application menu, for example with [`Menu::set_as_app_menu`] or
  /// [`AppHandle::set_menu`], otherwise it has no effect.
  ///
  /// A submenu with the [`WINDOW_SUBMENU_ID`] id is set as the Window menu
  /// automatically when its menu is set as the application menu.
  ///
  /// [`Menu::set_as_app_menu`]: crate::menu::Menu::set_as_app_menu
  /// [`AppHandle::set_menu`]: crate::AppHandle::set_menu
  /// [`WINDOW_SUBMENU_ID`]: crate::menu::WINDOW_SUBMENU_ID
  #[cfg(target_os = "macos")]
  pub fn set_as_windows_menu_for_nsapp(&self) -> crate::Result<()> {
    self.with_inner_blocking(move |inner| inner.set_as_windows_menu_for_nsapp())?;
    Ok(())
  }

  /// Set this submenu as the Help menu for the application on macOS.
  ///
  /// This will cause macOS to automatically add a search box to the menu.
  ///
  /// This must be called after the menu containing this submenu has been set as
  /// the application menu, for example with [`Menu::set_as_app_menu`] or
  /// [`AppHandle::set_menu`], otherwise it has no effect.
  ///
  /// A submenu with the [`HELP_SUBMENU_ID`] id is set as the Help menu
  /// automatically when its menu is set as the application menu.
  ///
  /// If no menu is set as the Help menu, macOS will automatically use any menu
  /// which has a title matching the localized word "Help".
  ///
  /// [`Menu::set_as_app_menu`]: crate::menu::Menu::set_as_app_menu
  /// [`AppHandle::set_menu`]: crate::AppHandle::set_menu
  /// [`HELP_SUBMENU_ID`]: crate::menu::HELP_SUBMENU_ID
  #[cfg(target_os = "macos")]
  pub fn set_as_help_menu_for_nsapp(&self) -> crate::Result<()> {
    self.with_inner_blocking(move |inner| inner.set_as_help_menu_for_nsapp())?;
    Ok(())
  }

  /// Change this submenu icon or remove it.
  pub fn set_icon(&self, icon: Option<crate::image::Image<'_>>) -> crate::Result<()> {
    let icon = match icon {
      Some(i) => Some(i.try_into()?),
      None => None,
    };
    self.with_inner_blocking(move |inner| inner.set_icon(icon))
  }

  /// Change this submenu icon, or remove it, and draw it as a [template](https://developer.apple.com/documentation/appkit/nsimage/1520017-template?language=objc).
  ///
  /// A template image is drawn using only its alpha channel, so the system recolours it to match
  /// the menu the way the built-in items do. [`Submenu::set_icon`] draws the icon as-is instead.
  ///
  /// ## Platform-specific:
  ///
  /// - **Windows / Linux:** Same as [`Submenu::set_icon`], as only macOS has template images.
  pub fn set_icon_templated(&self, icon: Option<crate::image::Image<'_>>) -> crate::Result<()> {
    #[cfg(target_os = "macos")]
    {
      let icon = match icon {
        Some(i) => Some(i.try_into()?),
        None => None,
      };
      self.with_inner_blocking(move |inner| inner.set_icon_templated(icon))?;
    }
    #[cfg(not(target_os = "macos"))]
    self.set_icon(icon)?;
    Ok(())
  }

  /// Whether this submenu's icon is drawn as a [template](https://developer.apple.com/documentation/appkit/nsimage/1520017-template?language=objc).
  ///
  /// See [`Submenu::set_icon_templated`].
  ///
  /// ## Platform-specific:
  ///
  /// - **Windows / Linux:** Always `false`, as only macOS has template images.
  pub fn icon_is_template(&self) -> crate::Result<bool> {
    #[cfg(target_os = "macos")]
    return self.with_inner_blocking(|inner| inner.icon_is_template());
    #[allow(unreachable_code)]
    Ok(false)
  }

  /// Change this submenu icon to a native image or remove it.
  ///
  /// Note that this overrides any icon set with [`Submenu::set_icon`].
  ///
  /// ## Platform-specific:
  ///
  /// - **Linux:** Known variants map to freedesktop icon names, so the icon is resolved by the
  ///   desktop icon theme and follows its light and dark variants.
  /// - **macOS:** Known variants map to AppKit image names.
  /// - **Windows:** Known variants map to stock shell icons where an equivalent exists, and the
  ///   submenu is drawn without an icon otherwise.
  pub fn set_native_icon(&self, icon: Option<NativeIcon>) -> crate::Result<()> {
    let icon = icon.map(Into::into);
    self.with_inner_blocking(move |inner| inner.set_native_icon(icon))
  }
}
