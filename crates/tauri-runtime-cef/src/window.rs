// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{
  sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, Sender},
  },
  time::{Duration, Instant},
};

use cef::ImplBrowserHost;
use raw_window_handle::HasWindowHandle;
use tauri_runtime::{
  Error, Icon, ProgressBarState, Result, UserAttentionType, UserEvent, WindowDispatch,
  dpi::{PhysicalPosition, PhysicalSize, Position, Size},
  monitor::Monitor,
  webview::{DetachedWebview, PendingWebview},
  window::{
    CursorIcon, DetachedWindow, DetachedWindowWebview, PendingWindow, RawWindow, WindowId,
    WindowSizeConstraints,
  },
};
use tauri_utils::{Theme, config::Color};
use winit::{
  event_loop::ActiveEventLoop,
  monitor::{Fullscreen, MonitorHandle},
  window::{Window as WinitWindow, WindowAttributes, WindowLevel},
};

use crate::platform::{EventLoopExt, MonitorExt};
#[cfg(any(
  windows,
  target_os = "macos",
  target_os = "linux",
  target_os = "dragonfly",
  target_os = "freebsd",
  target_os = "netbsd",
  target_os = "openbsd"
))]
use std::marker::PhantomData;
#[cfg(target_os = "macos")]
use winit::platform::macos::WindowExtMacOS;
#[cfg(windows)]
use winit::platform::windows::WindowExtWindows;

#[cfg(windows)]
use crate::window_handle::SoftbufferWindowHandle;
use crate::{
  cef_impl::{client as browser_client, request_context},
  runtime::{
    AfterWindowCreationCallback, CefRuntime, Message, RuntimeContext, WinitCefApp,
    WinitDragDropState,
  },
  webview::{AppWebview, CefWebviewDispatcher, PageFullscreen, create_webview_detached},
  window_builder::WindowBuilderWrapper,
  window_handle::SendRawWindowHandle,
};

#[cfg(any(
  target_os = "linux",
  target_os = "dragonfly",
  target_os = "freebsd",
  target_os = "netbsd",
  target_os = "openbsd"
))]
pub(crate) struct SendGtkWindow(*mut std::ffi::c_void);

#[cfg(any(
  target_os = "linux",
  target_os = "dragonfly",
  target_os = "freebsd",
  target_os = "netbsd",
  target_os = "openbsd"
))]
unsafe impl Send for SendGtkWindow {}

#[cfg(any(
  target_os = "linux",
  target_os = "dragonfly",
  target_os = "freebsd",
  target_os = "netbsd",
  target_os = "openbsd"
))]
pub(crate) struct SendGtkBox(*mut std::ffi::c_void);

#[cfg(any(
  target_os = "linux",
  target_os = "dragonfly",
  target_os = "freebsd",
  target_os = "netbsd",
  target_os = "openbsd"
))]
unsafe impl Send for SendGtkBox {}

pub(crate) fn tauri_theme_to_winit_theme(theme: Option<Theme>) -> Option<winit::window::Theme> {
  theme.map(|theme| match theme {
    Theme::Light => winit::window::Theme::Light,
    Theme::Dark => winit::window::Theme::Dark,
    _ => winit::window::Theme::Light,
  })
}

pub(crate) fn winit_theme_to_tauri_theme(theme: winit::window::Theme) -> Theme {
  match theme {
    winit::window::Theme::Light => Theme::Light,
    winit::window::Theme::Dark => Theme::Dark,
  }
}

fn tauri_resize_direction_to_winit(
  direction: tauri_runtime::ResizeDirection,
) -> winit::window::ResizeDirection {
  match direction {
    tauri_runtime::ResizeDirection::East => winit::window::ResizeDirection::East,
    tauri_runtime::ResizeDirection::North => winit::window::ResizeDirection::North,
    tauri_runtime::ResizeDirection::NorthEast => winit::window::ResizeDirection::NorthEast,
    tauri_runtime::ResizeDirection::NorthWest => winit::window::ResizeDirection::NorthWest,
    tauri_runtime::ResizeDirection::South => winit::window::ResizeDirection::South,
    tauri_runtime::ResizeDirection::SouthEast => winit::window::ResizeDirection::SouthEast,
    tauri_runtime::ResizeDirection::SouthWest => winit::window::ResizeDirection::SouthWest,
    tauri_runtime::ResizeDirection::West => winit::window::ResizeDirection::West,
  }
}

fn calculate_window_center_position(
  window_size: PhysicalSize<u32>,
  monitor: &MonitorHandle,
) -> PhysicalPosition<i32> {
  let work_area = monitor.work_area();
  PhysicalPosition::new(
    work_area.position.x + ((work_area.size.width as i32 - window_size.width as i32).max(0) / 2),
    work_area.position.y + ((work_area.size.height as i32 - window_size.height as i32).max(0) / 2),
  )
}

fn find_monitor_for_position(
  monitors: impl Iterator<Item = MonitorHandle>,
  position: Position,
) -> Option<MonitorHandle> {
  monitors.into_iter().find(|monitor| {
    let Some(monitor_position) = monitor.position() else {
      return false;
    };
    let Some(video_mode) = monitor.current_video_mode() else {
      return false;
    };

    let monitor_size = video_mode.size();
    let position = position.to_physical::<i32>(monitor.scale_factor());

    monitor_position.x <= position.x
      && position.x < monitor_position.x + monitor_size.width as i32
      && monitor_position.y <= position.y
      && position.y < monitor_position.y + monitor_size.height as i32
  })
}

fn clamp_surface_size(attrs: &WindowAttributes, scale_factor: f64) -> PhysicalSize<u32> {
  let mut size = attrs
    .surface_size
    .unwrap_or_else(|| PhysicalSize::new(800, 600).into())
    .to_physical::<u32>(scale_factor);

  if let Some(min_size) = attrs.min_surface_size {
    let min_size = min_size.to_physical::<u32>(scale_factor);
    size.width = size.width.max(min_size.width);
    size.height = size.height.max(min_size.height);
  }

  if let Some(max_size) = attrs.max_surface_size {
    let max_size = max_size.to_physical::<u32>(scale_factor);
    size.width = size.width.min(max_size.width);
    size.height = size.height.min(max_size.height);
  }

  size
}

fn apply_prevent_overflow(
  attrs: &mut WindowAttributes,
  window_size: &mut PhysicalSize<u32>,
  monitor: &MonitorHandle,
  margin: Size,
) {
  let work_area = monitor.work_area();
  let margin = margin.to_physical::<u32>(monitor.scale_factor());
  let constraint = PhysicalSize::new(
    work_area.size.width.saturating_sub(margin.width),
    work_area.size.height.saturating_sub(margin.height),
  );

  if window_size.width > constraint.width || window_size.height > constraint.height {
    window_size.width = window_size.width.min(constraint.width);
    window_size.height = window_size.height.min(constraint.height);
    attrs.surface_size = Some((*window_size).into());
  }
}

fn prepare_window_attributes(event_loop: &dyn ActiveEventLoop, attrs: &mut AppWindowAttrs) {
  if !attrs.center && attrs.prevent_overflow.is_none() {
    return;
  }

  let monitor = attrs
    .inner
    .position
    .and_then(|position| {
      let monitors = event_loop.available_monitors();
      find_monitor_for_position(monitors, position)
    })
    .or_else(|| event_loop.primary_monitor());

  let Some(monitor) = monitor else {
    return;
  };

  // `clamp_surface_size` is the requested client/surface size; the window
  // winit creates will be larger by the non-client frame (title bar + borders).
  // To center the *visible* window we have to account for that frame.
  let mut window_size = clamp_surface_size(&attrs.inner, monitor.scale_factor());

  // Left and right borders count toward the outer width (and so toward the
  // centered x position) but not toward the surface size. The title bar adds to
  // the visible height.
  #[allow(unused_mut)]
  let mut shadow_width: u32 = 0;
  #[cfg(windows)]
  if attrs.inner.decorations {
    use windows::Win32::{
      Foundation::RECT,
      UI::WindowsAndMessaging::{AdjustWindowRect, WS_OVERLAPPEDWINDOW},
    };

    let mut rect = RECT::default();
    if unsafe { AdjustWindowRect(&mut rect, WS_OVERLAPPEDWINDOW, false) }.is_ok() {
      shadow_width = (rect.right - rect.left) as u32;
      // `rect.top` is negative (the title bar above the client area);
      // `rect.bottom` is the bottom shadow, which we intentionally ignore.
      window_size.height += (-rect.top) as u32;
    }
  }

  if let Some(margin) = attrs.prevent_overflow {
    apply_prevent_overflow(&mut attrs.inner, &mut window_size, &monitor, margin);
  }

  if attrs.center {
    window_size.width += shadow_width;
    let position = calculate_window_center_position(window_size, &monitor);
    attrs.inner.position = Some(position.into());
  }
}

fn paired_size_constraint(
  width: Option<tauri_runtime::dpi::PixelUnit>,
  height: Option<tauri_runtime::dpi::PixelUnit>,
  unconstrained: u32,
) -> Option<Size> {
  match (width, height) {
    (
      Some(tauri_runtime::dpi::PixelUnit::Logical(width)),
      Some(tauri_runtime::dpi::PixelUnit::Logical(height)),
    ) => Some(Size::Logical(tauri_runtime::dpi::LogicalSize::new(
      width.into(),
      height.into(),
    ))),
    (
      Some(tauri_runtime::dpi::PixelUnit::Physical(width)),
      Some(tauri_runtime::dpi::PixelUnit::Physical(height)),
    ) => Some(Size::Physical(PhysicalSize::new(
      width.into(),
      height.into(),
    ))),
    (Some(tauri_runtime::dpi::PixelUnit::Logical(width)), None) => Some(Size::Logical(
      tauri_runtime::dpi::LogicalSize::new(width.into(), unconstrained as f64),
    )),
    (None, Some(tauri_runtime::dpi::PixelUnit::Logical(height))) => Some(Size::Logical(
      tauri_runtime::dpi::LogicalSize::new(unconstrained as f64, height.into()),
    )),
    (Some(tauri_runtime::dpi::PixelUnit::Physical(width)), None) => Some(Size::Physical(
      PhysicalSize::new(width.into(), unconstrained),
    )),
    (None, Some(tauri_runtime::dpi::PixelUnit::Physical(height))) => Some(Size::Physical(
      PhysicalSize::new(unconstrained, height.into()),
    )),
    _ => None,
  }
}

pub(crate) fn min_size_constraint(
  width: Option<tauri_runtime::dpi::PixelUnit>,
  height: Option<tauri_runtime::dpi::PixelUnit>,
) -> Option<Size> {
  paired_size_constraint(width, height, 0)
}

pub(crate) fn max_size_constraint(
  width: Option<tauri_runtime::dpi::PixelUnit>,
  height: Option<tauri_runtime::dpi::PixelUnit>,
) -> Option<Size> {
  paired_size_constraint(width, height, u32::MAX)
}

/// The monitor a fullscreen request targets. Kept as the request came in, rather than as a
/// resolved `MonitorHandle`, so that a request held back on macOS can be applied later (see
/// [`AppWindow::request_fullscreen`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum FullscreenTarget {
  /// The monitor the window is on (`set_fullscreen(true)`).
  CurrentMonitor,
  /// The monitor containing this physical position (`set_fullscreen_on_monitor`).
  MonitorAt(PhysicalPosition<f64>),
}

pub(crate) enum WindowMessage {
  Close,
  Destroy,
  ScaleFactor(Sender<Result<f64>>),
  InnerPosition(Sender<Result<PhysicalPosition<i32>>>),
  OuterPosition(Sender<Result<PhysicalPosition<i32>>>),
  InnerSize(Sender<Result<PhysicalSize<u32>>>),
  OuterSize(Sender<Result<PhysicalSize<u32>>>),
  IsFullscreen(Sender<Result<bool>>),
  IsMinimized(Sender<Result<bool>>),
  IsMaximized(Sender<Result<bool>>),
  IsFocused(Sender<Result<bool>>),
  IsDecorated(Sender<Result<bool>>),
  IsResizable(Sender<Result<bool>>),
  IsMaximizable(Sender<Result<bool>>),
  IsMinimizable(Sender<Result<bool>>),
  IsClosable(Sender<Result<bool>>),
  IsVisible(Sender<Result<bool>>),
  IsEnabled(Sender<Result<bool>>),
  IsAlwaysOnTop(Sender<Result<bool>>),
  Title(Sender<Result<String>>),
  CurrentMonitor(Sender<Result<Option<Monitor>>>),
  PrimaryMonitor(Sender<Result<Option<Monitor>>>),
  MonitorFromPoint(Sender<Result<Option<Monitor>>>, f64, f64),
  AvailableMonitors(Sender<Result<Vec<Monitor>>>),
  #[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  GtkWindow(Sender<Result<SendGtkWindow>>),
  #[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  DefaultVBox(Sender<Result<SendGtkBox>>),
  RawWindowHandle(Sender<Result<SendRawWindowHandle>>),
  Theme(Sender<Result<Theme>>),
  Center,
  RequestUserAttention(Option<UserAttentionType>),
  SetEnabled(bool),
  SetResizable(bool),
  SetMaximizable(bool),
  SetMinimizable(bool),
  SetClosable(bool),
  SetTitle(String),
  Maximize,
  Unmaximize,
  Minimize,
  Unminimize,
  Show,
  Hide,
  SetDecorations(bool),
  SetShadow(bool),
  SetAlwaysOnBottom(bool),
  SetAlwaysOnTop(bool),
  SetVisibleOnAllWorkspaces(bool),
  SetContentProtected(bool),
  SetSize(Size),
  SetMinSize(Option<Size>),
  SetMaxSize(Option<Size>),
  SetSizeConstraints(WindowSizeConstraints),
  SetPosition(Position),
  SetFullscreen(bool),
  SetFullscreenOnMonitor(PhysicalPosition<f64>),
  /// F11 (`IDC_FULLSCREEN`) outside page fullscreen.
  ToggleFullscreen,
  /// Applies the fullscreen request held back during a transition, now that it ended. See
  /// [`AppWindow::request_fullscreen`].
  #[cfg(target_os = "macos")]
  ApplyPendingFullscreen,
  #[cfg(target_os = "macos")]
  SetSimpleFullscreen(bool),
  SetFocus,
  // TODO: Implement SetFocusable, winit currently doesn't expose an API for it
  #[allow(unused)]
  SetFocusable(bool),
  SetIcon(Icon<'static>),
  SetSkipTaskbar(bool),
  SetCursorGrab(bool),
  SetCursorVisible(bool),
  SetCursorIcon(CursorIcon),
  SetCursorPosition(Position),
  SetIgnoreCursorEvents(bool),
  SetProgressBar(ProgressBarState),
  SetBadgeCount(Option<i64>, Option<String>),
  SetBadgeLabel(Option<String>),
  SetOverlayIcon(Option<Icon<'static>>),
  SetTitleBarStyle(tauri_utils::TitleBarStyle),
  SetTrafficLightPosition(Position),
  SetTheme(Option<Theme>),
  SetBackgroundColor(Option<Color>),
  StartDragging,
  StartResizeDragging(tauri_runtime::ResizeDirection),
}

#[cfg(windows)]
type SoftbufferSurface = softbuffer::Surface<SoftbufferWindowHandle, SoftbufferWindowHandle>;

/// Opaque identity of one runtime-owned native window lifetime. Reparented
/// webviews observe the destination token; same-label replacements never match.
#[derive(Clone)]
pub struct NativeWindowToken(Arc<()>);

impl NativeWindowToken {
  pub(crate) fn new() -> Self {
    Self(Arc::new(()))
  }
}

impl PartialEq for NativeWindowToken {
  fn eq(&self, other: &Self) -> bool {
    Arc::ptr_eq(&self.0, &other.0)
  }
}

impl Eq for NativeWindowToken {}

impl std::fmt::Debug for NativeWindowToken {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    formatter
      .debug_struct("NativeWindowToken")
      .finish_non_exhaustive()
  }
}

#[cfg(test)]
mod native_window_identity_tests {
  use super::NativeWindowToken;

  #[test]
  fn references_preserve_one_window_and_reject_replacements() {
    let first = NativeWindowToken::new();
    let retained_by_webview = first.clone();
    assert_eq!(first, retained_by_webview);
    let destination = NativeWindowToken::new();
    assert_ne!(retained_by_webview, destination);
    drop(first);
    assert_ne!(retained_by_webview, NativeWindowToken::new());
  }
}

/// How long to keep retrying the initial raise of a window created focused
/// before assuming it is never going to be mapped.
const PENDING_ACTIVATION_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct AppWindow {
  #[cfg(target_os = "android")]
  pub(crate) android: Arc<crate::platform::android::AndroidContext>,
  pub(crate) lifetime: NativeWindowToken,
  #[allow(unused)]
  pub(crate) id: WindowId,
  pub(crate) label: String,
  #[cfg(windows)]
  pub(crate) background_surface: Option<SoftbufferSurface>,
  pub(crate) window: Arc<dyn WinitWindow>,
  pub(crate) attrs: AppWindowAttrs,
  pub(crate) children: Vec<AppWebview>,
  pub(crate) native_drag_drop: Option<WinitDragDropState>,
  #[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  /// X11 parent for CEF browser children, sized to the GTK content area so
  /// GTK UI like menus stays outside the native CEF child-window stack.
  pub(crate) cef_host: crate::platform::linux::CefX11Host,
  /// Deadline for the initial raise of a window created focused, see
  /// [`WinitCefApp::apply_pending_activations`]. `None` once it has been
  /// raised or given up on.
  pub(crate) pending_activation: Option<Instant>,
  /// Holds fullscreen requests back while the window is animating a fullscreen
  /// transition, see [`AppWindow::request_fullscreen`].
  #[cfg(target_os = "macos")]
  pub(crate) fullscreen_transition:
    objc2::rc::Retained<crate::platform::macos::FullscreenTransition>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AppWindowAttrs {
  pub(crate) inner: WindowAttributes,
  pub(crate) center: bool,
  pub(crate) background_color: Option<Color>,
  pub(crate) prevent_overflow: Option<Size>,
  #[cfg(target_os = "macos")]
  pub(crate) traffic_light_position: Option<Position>,
  #[cfg(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  pub(crate) visible_on_all_workspaces: bool,
  #[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  pub(crate) skip_taskbar: bool,
  /// Parent this window is transient for, owning the reference transferred by
  /// [`WindowBuilder::transient_for`](tauri_runtime::window::WindowBuilder::transient_for).
  #[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  pub(crate) transient_for: Option<gtk::Window>,
}

impl AppWindow {
  pub(crate) fn center(&self) {
    let monitor = self.window.current_monitor();
    let monitor = monitor.or_else(|| self.window.primary_monitor());
    let Some(monitor) = monitor else {
      return;
    };

    #[allow(unused_mut)]
    let mut window_size = self.window.outer_size();

    // On Windows `outer_size` includes the invisible resize/shadow border, so
    // centering by it pushes the visible window down. Substitute the visible
    // frame height reported by DWM.
    #[cfg(windows)]
    if self.window.is_decorated()
      && let Some(visible_height) = self.dwm_visible_frame_height()
    {
      window_size.height = visible_height;
    }

    let position = calculate_window_center_position(window_size, &monitor);
    self.window.set_outer_position(Position::Physical(position));
  }

  /// Bring the window to the front and give it the input focus.
  ///
  /// `WinitWindow::focus_window` alone is not enough: on macOS it asks for
  /// activation through the deprecated `activateIgnoringOtherApps:`, which
  /// macOS 14+ ignores, and on X11 it asks the window manager to activate with
  /// the "application" source indication, which focus-stealing prevention
  /// routinely downgrades to a taskbar highlight. Both get a native nudge
  /// first.
  pub(crate) fn activate(&self) {
    #[cfg(target_os = "macos")]
    crate::platform::macos::activate_application();

    #[cfg(any(
      target_os = "linux",
      target_os = "dragonfly",
      target_os = "freebsd",
      target_os = "netbsd",
      target_os = "openbsd"
    ))]
    self.raise_native();

    self.window.focus_window();
  }

  /// Applies a fullscreen request; `None` leaves fullscreen.
  ///
  /// On macOS the request is held back while the window is animating a fullscreen transition
  /// and applied once it ended: AppKit drops `toggleFullScreen:` during one, and winit's own
  /// handling of that leaves its state out of step with the window's (see
  /// [`platform::macos::FullscreenTransition`](crate::platform::macos::FullscreenTransition)).
  /// The latest request wins, as it would have had the window been idle.
  pub(crate) fn request_fullscreen(&self, target: Option<FullscreenTarget>) {
    #[cfg(target_os = "macos")]
    if self.fullscreen_transition.in_progress() {
      self.fullscreen_transition.hold(target);
      return;
    }

    let fullscreen = match target {
      None => None,
      Some(FullscreenTarget::CurrentMonitor) => Some(Fullscreen::Borderless(None)),
      Some(FullscreenTarget::MonitorAt(position)) => {
        // same physical-coordinate lookup as `MonitorFromPoint`; a position outside every monitor is a no-op
        let monitor = self.window.available_monitors().find(|m| {
          let pos = m.position().unwrap_or_default();
          let vm = m.current_video_mode();
          let size = vm.map(|v| v.size()).unwrap_or_default();
          position.x >= pos.x as f64
            && position.x < pos.x as f64 + size.width as f64
            && position.y >= pos.y as f64
            && position.y < pos.y as f64 + size.height as f64
        });
        let Some(monitor) = monitor else {
          return;
        };
        Some(Fullscreen::Borderless(Some(monitor)))
      }
    };
    self.window.set_fullscreen(fullscreen);
  }

  /// A fullscreen request from the app or the user rather than a page: the window's
  /// fullscreen state is theirs from now on. Leaving fullscreen also takes every page out of
  /// HTML fullscreen, which would otherwise keep its fullscreen layout in a normal window.
  pub(crate) fn request_window_fullscreen(&mut self, target: Option<FullscreenTarget>) {
    for webview in &mut self.children {
      if webview.page_fullscreen == PageFullscreen::Off {
        continue;
      }
      if target.is_some() {
        webview.page_fullscreen = PageFullscreen::On { owns_window: false };
      } else {
        webview.page_fullscreen = PageFullscreen::Off;
        webview.host.exit_fullscreen(1);
      }
    }
    self.request_fullscreen(target);
  }

  /// F11: leaves fullscreen when the window is fullscreen (or about to be) or a page shows an
  /// element in HTML fullscreen, and enters it otherwise.
  pub(crate) fn toggle_fullscreen(&mut self) {
    let fullscreen = self.fullscreen_requested()
      || self
        .children
        .iter()
        .any(|webview| webview.page_fullscreen != PageFullscreen::Off);
    self.request_window_fullscreen((!fullscreen).then_some(FullscreenTarget::CurrentMonitor));
  }

  /// Whether the window is in fullscreen once the requests made so far are applied.
  ///
  /// On macOS a request made during a transition is held rather than handed to winit, so
  /// `Window::fullscreen` does not reflect it yet.
  fn fullscreen_requested(&self) -> bool {
    #[cfg(target_os = "macos")]
    if self.fullscreen_transition.in_progress()
      && let Some(pending) = self.fullscreen_transition.pending()
    {
      return pending.is_some();
    }
    self.window.fullscreen().is_some()
  }

  /// A page of `webview_id` entered or left HTML fullscreen.
  ///
  /// The window enters fullscreen with the first page that needs it and leaves once no page
  /// that put it there is still fullscreen; a window the app or the user made fullscreen
  /// stays that way.
  pub(crate) fn set_page_fullscreen(&mut self, webview_id: u32, fullscreen: bool) {
    let window_fullscreen = self.fullscreen_requested();
    let Some(webview) = self
      .children
      .iter_mut()
      .find(|webview| webview.webview_id == webview_id)
    else {
      return;
    };

    if fullscreen {
      if webview.page_fullscreen != PageFullscreen::Off {
        return;
      }
      webview.page_fullscreen = PageFullscreen::On {
        owns_window: !window_fullscreen,
      };
      if !window_fullscreen {
        self.request_fullscreen(Some(FullscreenTarget::CurrentMonitor));
      }
      return;
    }

    let previous = std::mem::take(&mut webview.page_fullscreen);
    if previous != (PageFullscreen::On { owns_window: true }) {
      return;
    }
    // Another page still in fullscreen keeps the window there, and restores it when it leaves.
    if let Some(other) = self
      .children
      .iter_mut()
      .find(|webview| webview.page_fullscreen != PageFullscreen::Off)
    {
      other.page_fullscreen = PageFullscreen::On { owns_window: true };
    } else {
      self.request_fullscreen(None);
    }
  }

  pub(crate) fn preferred_theme(&self) -> Option<Theme> {
    self
      .attrs
      .inner
      .preferred_theme
      .map(winit_theme_to_tauri_theme)
  }

  pub(crate) fn resolved_theme(&self, app_wide_theme: Option<Theme>) -> Option<Theme> {
    self.preferred_theme().or(app_wide_theme)
  }

  /// Size available for CEF child layout. On Linux this is the GTK content-area
  /// X11 host size, excluding GTK UI such as menus; elsewhere it is the window
  /// surface size.
  pub(crate) fn safe_surface_size(&self) -> PhysicalSize<u32> {
    #[cfg(any(
      target_os = "linux",
      target_os = "dragonfly",
      target_os = "freebsd",
      target_os = "netbsd",
      target_os = "openbsd"
    ))]
    {
      self.cef_host.size()
    }

    #[cfg(not(any(
      target_os = "linux",
      target_os = "dragonfly",
      target_os = "freebsd",
      target_os = "netbsd",
      target_os = "openbsd"
    )))]
    self.window.surface_size()
  }

  pub(crate) fn set_theme(&mut self, theme: Option<Theme>) {
    self.attrs.inner.preferred_theme = tauri_theme_to_winit_theme(theme);
    self.window.set_theme(tauri_theme_to_winit_theme(theme));
    self.apply_cef_theme(theme);
    #[cfg(target_os = "macos")]
    self.reapply_traffic_light_position_after_appearance_change();
  }

  fn apply_cef_theme(&self, theme: Option<Theme>) {
    for child in &self.children {
      let request_context = child.host.request_context();
      request_context::apply_theme_scheme(request_context.as_ref(), theme);
    }
  }
}

impl<T: UserEvent> WinitCefApp<T> {
  pub(crate) fn create_window(
    &mut self,
    event_loop: &dyn ActiveEventLoop,
    window_id: WindowId,
    webview_id: Option<u32>,
    pending: Box<PendingWindow<T, CefRuntime<T>>>,
    _after_window_creation: Option<AfterWindowCreationCallback>,
  ) -> Result<()> {
    let mut attrs = pending.window_builder.attrs.clone();
    if attrs.inner.preferred_theme.is_none() {
      attrs.inner.preferred_theme =
        tauri_theme_to_winit_theme(*self.context.app_wide_theme.lock().unwrap());
    }
    prepare_window_attributes(event_loop, &mut attrs);

    let window = event_loop
      .create_window(attrs.inner.clone())
      .map_err(|e| Error::CreateWindow(Box::new(e)))?;

    #[cfg(any(
      target_os = "linux",
      target_os = "dragonfly",
      target_os = "freebsd",
      target_os = "netbsd",
      target_os = "openbsd"
    ))]
    let cef_host = crate::platform::linux::CefX11Host::new(window.as_ref()).ok_or_else(|| {
      Error::CreateWindow("failed to create the X11 host for the CEF browser".into())
    })?;

    let winit_id = window.id();
    let pending_activation = (attrs.inner.active && attrs.inner.visible)
      .then(|| Instant::now() + PENDING_ACTIVATION_TIMEOUT);
    #[cfg(target_os = "macos")]
    let fullscreen_transition = {
      let context = self.context.clone();
      crate::platform::macos::FullscreenTransition::observe(
        &crate::platform::macos::nswindow(window.as_ref()),
        move || {
          let _ = context.send_message(Message::Window {
            window_id,
            message: WindowMessage::ApplyPendingFullscreen,
          });
        },
      )
    };
    let mut appwindow = AppWindow {
      #[cfg(target_os = "android")]
      android: self.context.android.clone(),
      lifetime: NativeWindowToken::new(),
      id: window_id,
      label: pending.label.clone(),
      #[cfg(windows)]
      background_surface: None,
      window: Arc::from(window),
      attrs,
      children: Vec::new(),
      native_drag_drop: None,
      #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
      ))]
      cef_host,
      pending_activation,
      #[cfg(target_os = "macos")]
      fullscreen_transition,
    };

    #[cfg(target_os = "macos")]
    {
      appwindow.apply_movability();
      appwindow.set_visible_on_all_workspaces(appwindow.attrs.visible_on_all_workspaces);
      if let Some(position) = &appwindow.attrs.traffic_light_position {
        appwindow.set_traffic_light_position(position);
      }
    }

    #[cfg(any(
      target_os = "linux",
      target_os = "dragonfly",
      target_os = "freebsd",
      target_os = "netbsd",
      target_os = "openbsd"
    ))]
    {
      appwindow.set_visible_on_all_workspaces(appwindow.attrs.visible_on_all_workspaces);
      appwindow.set_skip_taskbar(appwindow.attrs.skip_taskbar);
      appwindow.apply_transient_for();
    }

    #[cfg(windows)]
    appwindow.draw_background_surface();

    #[cfg(not(windows))]
    if appwindow.attrs.background_color.is_some() {
      appwindow.set_background_color(appwindow.attrs.background_color);
    }

    #[cfg(any(
      target_os = "linux",
      target_os = "dragonfly",
      target_os = "freebsd",
      target_os = "netbsd",
      target_os = "openbsd"
    ))]
    if let Some(after_window_creation) = _after_window_creation {
      use gtk::glib::translate::ToGlibPtr;
      use winit_gtk4::WindowExtGtk4;

      let gtk_window = appwindow.window.gtk_window().unwrap();
      let default_vbox = appwindow.cef_host.default_vbox();
      after_window_creation(RawWindow {
        gtk_window: {
          let ptr: *mut gtk::ffi::GtkApplicationWindow = gtk_window.to_glib_none().0;
          ptr as *mut std::ffi::c_void
        },
        default_vbox: Some({
          let ptr: *mut gtk::ffi::GtkBox = default_vbox.to_glib_none().0;
          ptr as *mut std::ffi::c_void
        }),
        _marker: &PhantomData,
      });
    }

    #[cfg(any(windows, target_os = "macos"))]
    if let Some(after_window_creation) = _after_window_creation {
      after_window_creation(RawWindow {
        #[cfg(windows)]
        hwnd: appwindow.hwnd().0 as isize,
        _marker: &PhantomData,
      });
    }

    // Build the initial webview against the not-yet-registered window so a
    // creation failure surfaces to the caller without leaving the window in
    // state to roll back.
    if let (Some(webview_id), Some(webview)) = (webview_id, pending.webview) {
      Self::build_and_attach_webview(
        &self.context,
        &self.scheme_registry,
        &mut self.state.live_browsers,
        &mut appwindow,
        webview_id,
        browser_client::DragDropEventTarget::Window,
        webview,
      )?;
    }

    self
      .state
      .winid_id_to_window_id_map
      .insert(winit_id, window_id);
    self.state.windows.insert(window_id, appwindow);

    Ok(())
  }

  /// Bring windows that were created focused to the front.
  ///
  /// winit applies [`WindowAttributes::active`] unevenly: X11 ignores it
  /// outright, and on macOS/Windows it only orders the window front *within*
  /// the application without pulling the process to the foreground. A window
  /// created while another app owns the foreground - a terminal running
  /// `tauri dev`, say - is then left buried behind it. Raising it ourselves
  /// once it is on screen makes the initial activation deterministic.
  ///
  /// `focus_window` is a no-op while the backend still considers the window
  /// unmapped (X11 only reports it visible once the server sends
  /// `VisibilityNotify`, which lands after `create_window` returns), so keep
  /// the request pending until winit reports the window visible, and drop it
  /// after [`PENDING_ACTIVATION_TIMEOUT`] so a window that never maps does not
  /// pop to the front minutes later.
  pub(crate) fn apply_pending_activations(&mut self) {
    let now = Instant::now();
    for appwindow in self.state.windows.values_mut() {
      let Some(deadline) = appwindow.pending_activation else {
        continue;
      };

      if appwindow.window.is_visible() == Some(false) {
        if now < deadline {
          continue;
        }
        appwindow.pending_activation = None;
        continue;
      }

      appwindow.activate();
      appwindow.pending_activation = None;
    }
  }

  /// Re-lays out the CEF children of every window whose X11 host was resized by GTK without the
  /// toplevel changing size.
  ///
  /// GTK owns the content area, so attaching, hiding or showing a menu bar moves and resizes the
  /// host while winit reports no `SurfaceResized` for the toplevel. Without this the children
  /// would keep the bounds computed against the previous host size until the user resizes the
  /// window.
  #[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  pub(crate) fn apply_pending_host_layouts(&mut self) {
    for appwindow in self.state.windows.values() {
      if appwindow.cef_host.take_needs_relayout() {
        crate::webview::layout_app_window(appwindow);
      }
    }
  }

  pub(crate) fn handle_window_message(
    &mut self,
    event_loop: &dyn ActiveEventLoop,
    window_id: WindowId,
    message: WindowMessage,
  ) {
    // Handle Close and Destroy messages first to avoid borrowing issues with the window.
    match message {
      WindowMessage::Close => {
        self.request_window_close(window_id, event_loop);
        return;
      }
      WindowMessage::Destroy => {
        self.close_window(window_id, event_loop);
        return;
      }
      _ => {}
    }

    let Some(appwindow) = self.state.windows.get_mut(&window_id) else {
      return;
    };
    let window = &appwindow.window;

    match message {
      WindowMessage::Close | WindowMessage::Destroy => unreachable!("handled before borrowing"),
      WindowMessage::ScaleFactor(tx) => _ = tx.send(Ok(window.scale_factor())),
      WindowMessage::InnerSize(tx) => _ = tx.send(Ok(window.surface_size())),
      WindowMessage::OuterSize(tx) => _ = tx.send(Ok(window.outer_size())),
      WindowMessage::IsFullscreen(tx) => _ = tx.send(Ok(window.fullscreen().is_some())),
      WindowMessage::IsMinimized(tx) => _ = tx.send(Ok(window.is_minimized().unwrap_or(false))),
      WindowMessage::IsMaximized(tx) => _ = tx.send(Ok(window.is_maximized())),
      WindowMessage::IsFocused(tx) => _ = tx.send(Ok(window.has_focus())),
      WindowMessage::IsDecorated(tx) => _ = tx.send(Ok(window.is_decorated())),
      WindowMessage::IsResizable(tx) => _ = tx.send(Ok(window.is_resizable())),
      WindowMessage::IsMaximizable(tx) => {
        let is_maximizable = window
          .enabled_buttons()
          .contains(winit::window::WindowButtons::MAXIMIZE);
        let _ = tx.send(Ok(is_maximizable));
      }
      WindowMessage::IsMinimizable(tx) => {
        let is_minimizable = window
          .enabled_buttons()
          .contains(winit::window::WindowButtons::MINIMIZE);
        let _ = tx.send(Ok(is_minimizable));
      }
      WindowMessage::IsClosable(tx) => {
        let is_closable = window
          .enabled_buttons()
          .contains(winit::window::WindowButtons::CLOSE);
        let _ = tx.send(Ok(is_closable));
      }
      WindowMessage::IsVisible(tx) => _ = tx.send(Ok(window.is_visible().unwrap_or(true))),
      WindowMessage::IsEnabled(tx) => _ = tx.send(Ok(appwindow.is_enabled())),
      WindowMessage::IsAlwaysOnTop(tx) => {
        let is_on_top = appwindow.attrs.inner.window_level == WindowLevel::AlwaysOnTop;
        let _ = tx.send(Ok(is_on_top));
      }
      WindowMessage::Title(tx) => _ = tx.send(Ok(window.title())),
      WindowMessage::InnerPosition(tx) => _ = tx.send(Ok(window.surface_position())),
      WindowMessage::OuterPosition(tx) => {
        let pos = window
          .outer_position()
          .map_err(|_| Error::FailedToGetMonitor);
        let _ = tx.send(pos);
      }
      WindowMessage::CurrentMonitor(tx) => {
        let current = window.current_monitor();
        let current = current.map(|m| winit_monitor_to_tauri_monitor(&m));
        let _ = tx.send(Ok(current));
      }
      WindowMessage::PrimaryMonitor(tx) => {
        let primary = window.primary_monitor();
        let primary = primary.map(|m| winit_monitor_to_tauri_monitor(&m));
        let _ = tx.send(Ok(primary));
      }
      WindowMessage::MonitorFromPoint(tx, x, y) => {
        let mut available_monitors = window.available_monitors();
        let monitor = available_monitors
          .find(|m| {
            let pos = m.position().unwrap_or_default();
            let vm = m.current_video_mode();
            let size = vm.map(|v| v.size()).unwrap_or_default();
            x >= pos.x as f64
              && x <= pos.x as f64 + size.width as f64
              && y >= pos.y as f64
              && y <= pos.y as f64 + size.height as f64
          })
          .map(|m| winit_monitor_to_tauri_monitor(&m));
        let _ = tx.send(Ok(monitor));
      }
      WindowMessage::AvailableMonitors(tx) => {
        let monitors = window
          .available_monitors()
          .map(|m| winit_monitor_to_tauri_monitor(&m))
          .collect();
        let _ = tx.send(Ok(monitors));
      }
      #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
      ))]
      WindowMessage::GtkWindow(tx) => {
        use gtk::glib::translate::ToGlibPtr;
        use winit_gtk4::WindowExtGtk4;

        let gtk_window = appwindow.window.gtk_window().unwrap();
        let ptr: *mut gtk::ffi::GtkApplicationWindow = gtk_window.to_glib_full();
        let _ = tx.send(Ok(SendGtkWindow(ptr as *mut std::ffi::c_void)));
      }
      #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
      ))]
      WindowMessage::DefaultVBox(tx) => {
        use gtk::glib::translate::ToGlibPtr;

        let default_vbox = appwindow.cef_host.default_vbox();
        let ptr: *mut gtk::ffi::GtkBox = default_vbox.to_glib_full();
        let _ = tx.send(Ok(SendGtkBox(ptr as *mut std::ffi::c_void)));
      }
      WindowMessage::RawWindowHandle(tx) => {
        let handle = window.window_handle();
        let send_handle = handle
          .map(|h| SendRawWindowHandle(h.as_raw()))
          .map_err(|_| Error::FailedToSendMessage);
        let _ = tx.send(send_handle);
      }
      WindowMessage::Theme(tx) => {
        let theme = window.theme();
        let theme = theme.map(winit_theme_to_tauri_theme);
        let theme = theme.unwrap_or(Theme::Light);
        let _ = tx.send(Ok(theme));
      }
      WindowMessage::Center => {
        appwindow.center();
      }
      WindowMessage::RequestUserAttention(attention) => {
        window.request_user_attention(match attention {
          Some(UserAttentionType::Critical) => Some(winit::window::UserAttentionType::Critical),
          Some(UserAttentionType::Informational) => {
            Some(winit::window::UserAttentionType::Informational)
          }
          None => None,
        })
      }
      WindowMessage::SetEnabled(value) => appwindow.set_enabled(value),
      WindowMessage::SetResizable(value) => window.set_resizable(value),
      WindowMessage::SetTitle(title) => window.set_title(&title),
      WindowMessage::Maximize => window.set_maximized(true),
      WindowMessage::Unmaximize => window.set_maximized(false),
      WindowMessage::Minimize => window.set_minimized(true),
      WindowMessage::Unminimize => window.set_minimized(false),
      WindowMessage::Show => window.set_visible(true),
      WindowMessage::Hide => window.set_visible(false),
      WindowMessage::SetDecorations(value) => {
        window.set_decorations(value);
        #[cfg(target_os = "macos")]
        appwindow.apply_movability();
      }
      WindowMessage::SetSize(size) => _ = window.request_surface_size(size),
      WindowMessage::SetPosition(position) => window.set_outer_position(position),
      WindowMessage::SetFullscreen(value) => {
        appwindow.request_window_fullscreen(value.then_some(FullscreenTarget::CurrentMonitor))
      }
      WindowMessage::SetFullscreenOnMonitor(position) => {
        appwindow.request_window_fullscreen(Some(FullscreenTarget::MonitorAt(position)))
      }
      WindowMessage::ToggleFullscreen => appwindow.toggle_fullscreen(),
      #[cfg(target_os = "macos")]
      WindowMessage::ApplyPendingFullscreen => {
        if let Some(target) = appwindow.fullscreen_transition.take_pending() {
          appwindow.request_fullscreen(target);
        }
      }
      #[cfg(target_os = "macos")]
      WindowMessage::SetSimpleFullscreen(value) => {
        let changed = window.set_simple_fullscreen(value);
        if changed && !value {
          appwindow.apply_movability();
        }
      }
      WindowMessage::SetFocus => appwindow.activate(),
      WindowMessage::SetMinSize(min_size) => window.set_min_surface_size(min_size),
      WindowMessage::SetMaxSize(max_size) => window.set_max_surface_size(max_size),
      WindowMessage::SetMaximizable(value) => {
        let mut buttons = window.enabled_buttons();
        buttons.set(winit::window::WindowButtons::MAXIMIZE, value);
        window.set_enabled_buttons(buttons);
      }
      WindowMessage::SetMinimizable(value) => {
        let mut buttons = window.enabled_buttons();
        buttons.set(winit::window::WindowButtons::MINIMIZE, value);
        window.set_enabled_buttons(buttons);
      }
      WindowMessage::SetClosable(value) => {
        let mut buttons = window.enabled_buttons();
        buttons.set(winit::window::WindowButtons::CLOSE, value);
        window.set_enabled_buttons(buttons);
      }
      WindowMessage::SetAlwaysOnBottom(value) => {
        let level = match value {
          true => WindowLevel::AlwaysOnBottom,
          false => WindowLevel::Normal,
        };
        appwindow.attrs.inner.window_level = level;
        window.set_window_level(level);
      }
      WindowMessage::SetAlwaysOnTop(value) => {
        let level = match value {
          true => WindowLevel::AlwaysOnTop,
          false => WindowLevel::Normal,
        };
        appwindow.attrs.inner.window_level = level;
        window.set_window_level(level);
      }
      WindowMessage::SetVisibleOnAllWorkspaces(_value) => {
        #[cfg(target_os = "macos")]
        {
          appwindow.attrs.visible_on_all_workspaces = _value;
          appwindow.set_visible_on_all_workspaces(_value);
        }
        #[cfg(any(
          target_os = "linux",
          target_os = "dragonfly",
          target_os = "freebsd",
          target_os = "netbsd",
          target_os = "openbsd"
        ))]
        {
          appwindow.attrs.visible_on_all_workspaces = _value;
          appwindow.set_visible_on_all_workspaces(_value);
        }
      }
      WindowMessage::SetContentProtected(value) => window.set_content_protected(value),
      WindowMessage::SetIcon(icon) => {
        if let Ok(icon) = super::window::tauri_icon_to_winit_icon(icon) {
          window.set_window_icon(Some(icon))
        }
      }
      WindowMessage::SetSkipTaskbar(_value) => {
        #[cfg(windows)]
        window.set_skip_taskbar(_value);
        #[cfg(any(
          target_os = "linux",
          target_os = "dragonfly",
          target_os = "freebsd",
          target_os = "netbsd",
          target_os = "openbsd"
        ))]
        appwindow.set_skip_taskbar(_value);
      }
      WindowMessage::SetShadow(_value) => {
        #[cfg(windows)]
        window.set_undecorated_shadow(_value);
        #[cfg(target_os = "macos")]
        window.set_has_shadow(_value);
      }
      WindowMessage::SetCursorGrab(value) => {
        let _ = window.set_cursor_grab(match value {
          true => winit::window::CursorGrabMode::Confined,
          false => winit::window::CursorGrabMode::None,
        });
      }
      WindowMessage::SetCursorVisible(value) => window.set_cursor_visible(value),
      WindowMessage::SetCursorIcon(value) => {
        let cursor_icon = tauri_cursor_to_winit_cursor(value);
        window.set_cursor(cursor_icon.into())
      }
      WindowMessage::SetCursorPosition(value) => _ = window.set_cursor_position(value),
      WindowMessage::SetIgnoreCursorEvents(value) => _ = window.set_cursor_hittest(!value),

      WindowMessage::SetTrafficLightPosition(_position) => {
        #[cfg(target_os = "macos")]
        {
          appwindow.attrs.traffic_light_position = Some(_position);
          appwindow.set_traffic_light_position(&_position);
        }
      }
      WindowMessage::SetTitleBarStyle(_style) => {
        #[cfg(target_os = "macos")]
        appwindow.set_title_bar_style(_style);
      }
      WindowMessage::SetBackgroundColor(color) => {
        appwindow.attrs.background_color = color;
        appwindow.set_background_color(color);
      }
      WindowMessage::SetTheme(theme) => appwindow.set_theme(theme),
      WindowMessage::SetBadgeCount(count, desktop_filename) => {
        event_loop.set_badge_count(count, desktop_filename)
      }
      WindowMessage::SetBadgeLabel(label) => event_loop.set_badge_label(label),
      WindowMessage::SetOverlayIcon(_icon) => {
        #[cfg(windows)]
        appwindow.set_overlay_icon(_icon);
      }
      WindowMessage::StartDragging => _ = window.drag_window(),
      WindowMessage::StartResizeDragging(direction) => {
        let _ = window.drag_resize_window(tauri_resize_direction_to_winit(direction));
      }
      WindowMessage::SetSizeConstraints(constraints) => {
        // TODO: upstream individual width/height size constraints to winit.
        let min_size = min_size_constraint(constraints.min_width, constraints.min_height);
        let max_size = max_size_constraint(constraints.max_width, constraints.max_height);
        window.set_min_surface_size(min_size);
        window.set_max_surface_size(max_size);
      }

      WindowMessage::SetFocusable(_) => {
        // TODO
      }
      WindowMessage::SetProgressBar(state) => {
        #[cfg(target_os = "macos")]
        event_loop.set_progress_bar(state);
        #[cfg(not(target_os = "macos"))]
        appwindow.set_progress_bar(state);
      }
    }
  }
}

#[derive(Debug, Clone)]
pub struct CefWindowDispatcher<T: UserEvent> {
  pub(crate) window_id: WindowId,
  pub(crate) context: RuntimeContext<T>,
}

fn getter<T: UserEvent, R>(
  context: &RuntimeContext<T>,
  message: Message<T>,
  receiver: Receiver<Result<R>>,
) -> Result<R> {
  context.send_message(message)?;
  receiver.recv().map_err(|_| Error::FailedToReceiveMessage)?
}

macro_rules! window_getter {
  ($self:ident, $variant:ident) => {{
    let (tx, rx) = mpsc::channel();
    getter(
      &$self.context,
      Message::Window {
        window_id: $self.window_id,
        message: WindowMessage::$variant(tx),
      },
      rx,
    )
  }};
}

impl<T: UserEvent> WindowDispatch<T> for CefWindowDispatcher<T> {
  type Runtime = CefRuntime<T>;
  type WindowBuilder = WindowBuilderWrapper;

  fn run_on_main_thread<F: FnOnce() + Send + 'static>(&self, f: F) -> Result<()> {
    self.context.run_on_main_thread(f)
  }

  fn scale_factor(&self) -> Result<f64> {
    window_getter!(self, ScaleFactor)
  }

  fn inner_position(&self) -> Result<PhysicalPosition<i32>> {
    window_getter!(self, InnerPosition)
  }

  fn outer_position(&self) -> Result<PhysicalPosition<i32>> {
    window_getter!(self, OuterPosition)
  }

  fn inner_size(&self) -> Result<PhysicalSize<u32>> {
    window_getter!(self, InnerSize)
  }

  fn outer_size(&self) -> Result<PhysicalSize<u32>> {
    window_getter!(self, OuterSize)
  }

  fn is_fullscreen(&self) -> Result<bool> {
    window_getter!(self, IsFullscreen)
  }

  fn is_minimized(&self) -> Result<bool> {
    window_getter!(self, IsMinimized)
  }

  fn is_maximized(&self) -> Result<bool> {
    window_getter!(self, IsMaximized)
  }

  fn is_focused(&self) -> Result<bool> {
    window_getter!(self, IsFocused)
  }

  fn is_decorated(&self) -> Result<bool> {
    window_getter!(self, IsDecorated)
  }

  fn is_resizable(&self) -> Result<bool> {
    window_getter!(self, IsResizable)
  }

  fn is_maximizable(&self) -> Result<bool> {
    window_getter!(self, IsMaximizable)
  }

  fn is_minimizable(&self) -> Result<bool> {
    window_getter!(self, IsMinimizable)
  }

  fn is_closable(&self) -> Result<bool> {
    window_getter!(self, IsClosable)
  }

  fn is_visible(&self) -> Result<bool> {
    window_getter!(self, IsVisible)
  }

  fn is_enabled(&self) -> Result<bool> {
    window_getter!(self, IsEnabled)
  }

  fn is_always_on_top(&self) -> Result<bool> {
    window_getter!(self, IsAlwaysOnTop)
  }

  fn title(&self) -> Result<String> {
    window_getter!(self, Title)
  }

  fn current_monitor(&self) -> Result<Option<Monitor>> {
    window_getter!(self, CurrentMonitor)
  }

  fn primary_monitor(&self) -> Result<Option<Monitor>> {
    window_getter!(self, PrimaryMonitor)
  }

  fn monitor_from_point(&self, x: f64, y: f64) -> Result<Option<Monitor>> {
    let (tx, rx) = mpsc::channel();
    getter(
      &self.context,
      Message::Window {
        window_id: self.window_id,
        message: WindowMessage::MonitorFromPoint(tx, x, y),
      },
      rx,
    )
  }

  fn available_monitors(&self) -> Result<Vec<Monitor>> {
    window_getter!(self, AvailableMonitors)
  }

  #[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  fn gtk_window(&self) -> Result<*mut std::ffi::c_void> {
    window_getter!(self, GtkWindow).map(|gtk_window| gtk_window.0)
  }

  #[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
  ))]
  fn default_vbox(&self) -> Result<*mut std::ffi::c_void> {
    window_getter!(self, DefaultVBox).map(|gtk_box| gtk_box.0)
  }

  fn window_handle(
    &self,
  ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
    let handle: Result<SendRawWindowHandle> = window_getter!(self, RawWindowHandle);
    let handle = handle.map_err(|_| raw_window_handle::HandleError::Unavailable)?;
    Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(handle.0) })
  }

  #[cfg(target_os = "android")]
  fn activity_name(&self) -> Result<String> {
    Ok(self.context.android.with_env(|env, activity| {
      let class = env
        .call_method(activity, "getClass", "()Ljava/lang/Class;", &[])
        .unwrap()
        .l()
        .unwrap();
      let name = env
        .call_method(class, "getName", "()Ljava/lang/String;", &[])
        .unwrap()
        .l()
        .unwrap();
      env
        .get_string(&jni::objects::JString::from(name))
        .unwrap()
        .into()
    }))
  }

  fn theme(&self) -> Result<Theme> {
    window_getter!(self, Theme)
  }

  fn center(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::Center,
    })
  }

  fn request_user_attention(&self, request_type: Option<UserAttentionType>) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::RequestUserAttention(request_type),
    })
  }

  fn create_window<F: Fn(RawWindow<'_>) + Send + 'static>(
    &mut self,
    pending: PendingWindow<T, Self::Runtime>,
    after_window_creation: Option<F>,
  ) -> Result<DetachedWindow<T, Self::Runtime>> {
    create_window_detached(&self.context, pending, after_window_creation)
  }

  fn create_webview(
    &mut self,
    pending: PendingWebview<T, Self::Runtime>,
  ) -> Result<DetachedWebview<T, Self::Runtime>> {
    create_webview_detached(&self.context, self.window_id, pending)
  }

  fn set_resizable(&self, resizable: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetResizable(resizable),
    })
  }

  fn set_enabled(&self, enabled: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetEnabled(enabled),
    })
  }

  fn set_maximizable(&self, maximizable: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetMaximizable(maximizable),
    })
  }

  fn set_minimizable(&self, minimizable: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetMinimizable(minimizable),
    })
  }

  fn set_closable(&self, closable: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetClosable(closable),
    })
  }

  fn set_title<S: Into<String>>(&self, title: S) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetTitle(title.into()),
    })
  }

  fn maximize(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::Maximize,
    })
  }

  fn unmaximize(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::Unmaximize,
    })
  }

  fn minimize(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::Minimize,
    })
  }

  fn unminimize(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::Unminimize,
    })
  }

  fn show(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::Show,
    })
  }

  fn hide(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::Hide,
    })
  }

  fn close(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::Close,
    })
  }

  fn destroy(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::Destroy,
    })
  }

  fn set_decorations(&self, decorations: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetDecorations(decorations),
    })
  }

  fn set_shadow(&self, enable: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetShadow(enable),
    })
  }

  fn set_always_on_bottom(&self, value: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetAlwaysOnBottom(value),
    })
  }

  fn set_always_on_top(&self, value: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetAlwaysOnTop(value),
    })
  }

  fn set_visible_on_all_workspaces(&self, value: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetVisibleOnAllWorkspaces(value),
    })
  }

  fn set_content_protected(&self, protected: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetContentProtected(protected),
    })
  }

  fn set_size(&self, size: Size) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetSize(size),
    })
  }

  fn set_min_size(&self, size: Option<Size>) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetMinSize(size),
    })
  }

  fn set_max_size(&self, size: Option<Size>) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetMaxSize(size),
    })
  }

  fn set_size_constraints(&self, constraints: WindowSizeConstraints) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetSizeConstraints(constraints),
    })
  }

  fn set_position(&self, position: Position) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetPosition(position),
    })
  }

  fn set_fullscreen(&self, fullscreen: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetFullscreen(fullscreen),
    })
  }

  fn set_fullscreen_on_monitor(&self, position: PhysicalPosition<f64>) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetFullscreenOnMonitor(position),
    })
  }

  #[cfg(target_os = "macos")]
  fn set_simple_fullscreen(&self, enable: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetSimpleFullscreen(enable),
    })
  }

  fn set_focus(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetFocus,
    })
  }

  fn set_focusable(&self, focusable: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetFocusable(focusable),
    })
  }

  fn set_icon(&self, icon: Icon) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetIcon(icon.into_owned()),
    })
  }

  fn set_skip_taskbar(&self, skip: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetSkipTaskbar(skip),
    })
  }

  fn set_cursor_grab(&self, grab: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetCursorGrab(grab),
    })
  }

  fn set_cursor_visible(&self, visible: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetCursorVisible(visible),
    })
  }

  fn set_cursor_icon(&self, icon: CursorIcon) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetCursorIcon(icon),
    })
  }

  fn set_cursor_position<Pos: Into<Position>>(&self, position: Pos) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetCursorPosition(position.into()),
    })
  }

  fn set_ignore_cursor_events(&self, ignore: bool) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetIgnoreCursorEvents(ignore),
    })
  }

  fn start_dragging(&self) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::StartDragging,
    })
  }

  fn start_resize_dragging(&self, direction: tauri_runtime::ResizeDirection) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::StartResizeDragging(direction),
    })
  }

  fn set_badge_count(&self, count: Option<i64>, desktop_filename: Option<String>) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetBadgeCount(count, desktop_filename),
    })
  }

  fn set_badge_label(&self, label: Option<String>) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetBadgeLabel(label),
    })
  }

  fn set_overlay_icon(&self, icon: Option<Icon>) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetOverlayIcon(icon.map(Icon::into_owned)),
    })
  }

  fn set_progress_bar(&self, progress_state: ProgressBarState) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetProgressBar(progress_state),
    })
  }

  fn set_title_bar_style(&self, style: tauri_utils::TitleBarStyle) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetTitleBarStyle(style),
    })
  }

  fn set_traffic_light_position(&self, position: Position) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetTrafficLightPosition(position),
    })
  }

  fn set_theme(&self, theme: Option<Theme>) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetTheme(theme),
    })
  }

  fn set_background_color(&self, color: Option<Color>) -> Result<()> {
    self.context.send_message(Message::Window {
      window_id: self.window_id,
      message: WindowMessage::SetBackgroundColor(color),
    })
  }
}

pub(crate) fn create_window_detached<T, F>(
  context: &RuntimeContext<T>,
  pending: PendingWindow<T, CefRuntime<T>>,
  after_window_creation: Option<F>,
) -> Result<DetachedWindow<T, CefRuntime<T>>>
where
  T: UserEvent,
  F: Fn(RawWindow<'_>) + Send + 'static,
{
  let label = pending.label.clone();
  let window_id = context.next_window_id();
  let (webview_id, use_https_scheme, devtools) = pending
    .webview
    .as_ref()
    .map(|w| {
      (
        Some(context.next_webview_id()),
        w.webview_attributes.use_https_scheme,
        w.webview_attributes.devtools,
      )
    })
    .unwrap_or((None, false, None));

  let after_window_creation: Option<AfterWindowCreationCallback> =
    after_window_creation.map(|f| Box::new(f) as _);
  let (result_tx, result_rx) = mpsc::channel();
  context.run_on_main_thread_with_app(move |app, event_loop| {
    let result = app.create_window(
      event_loop,
      window_id,
      webview_id,
      Box::new(pending),
      after_window_creation,
    );
    // The caller stopped waiting: see `RuntimeContext::wait_for_creation`.
    if let Err(mpsc::SendError(Err(error))) = result_tx.send(result) {
      log::error!("failed to create window: {error}");
    }
  })?;
  // Wait until the event loop has created the window so a creation failure is
  // surfaced to the caller instead of leaving a detached, dead window.
  context.wait_for_creation(result_rx)?;

  let webview = webview_id.map(|webview_id| DetachedWindowWebview {
    webview: DetachedWebview {
      label: label.clone(),
      dispatcher: CefWebviewDispatcher {
        window_id: Arc::new(Mutex::new(window_id)),
        webview_id,
        context: context.clone(),
      },
    },
    use_https_scheme,
    devtools,
  });

  Ok(DetachedWindow {
    id: window_id,
    label,
    dispatcher: CefWindowDispatcher {
      window_id,
      context: context.clone(),
    },
    webview,
  })
}

pub(crate) fn winit_monitor_to_tauri_monitor(monitor: &winit::monitor::MonitorHandle) -> Monitor {
  Monitor {
    name: monitor.name().map(|s| s.to_string()),
    scale_factor: monitor.scale_factor(),
    position: monitor.position().unwrap_or_default(),
    size: monitor
      .current_video_mode()
      .map(|v| v.size())
      .unwrap_or_default(),
    work_area: monitor.work_area(),
  }
}

pub(crate) fn tauri_icon_to_winit_icon(icon: Icon) -> Result<winit::icon::Icon> {
  winit::icon::RgbaIcon::new(icon.rgba.into_owned(), icon.width, icon.height)
    .map(Into::into)
    .map_err(|e| tauri_runtime::Error::InvalidIcon(e.into()))
}

fn tauri_cursor_to_winit_cursor(cursor: CursorIcon) -> winit::cursor::CursorIcon {
  match cursor {
    CursorIcon::Default => winit::cursor::CursorIcon::Default,
    CursorIcon::Crosshair => winit::cursor::CursorIcon::Crosshair,
    CursorIcon::Hand => winit::cursor::CursorIcon::Grab,
    CursorIcon::Arrow => winit::cursor::CursorIcon::Default,
    CursorIcon::Move => winit::cursor::CursorIcon::Move,
    CursorIcon::Text => winit::cursor::CursorIcon::Text,
    CursorIcon::Wait => winit::cursor::CursorIcon::Wait,
    CursorIcon::Help => winit::cursor::CursorIcon::Help,
    CursorIcon::Progress => winit::cursor::CursorIcon::Progress,
    CursorIcon::NotAllowed => winit::cursor::CursorIcon::NotAllowed,
    CursorIcon::ContextMenu => winit::cursor::CursorIcon::ContextMenu,
    CursorIcon::Cell => winit::cursor::CursorIcon::Cell,
    CursorIcon::VerticalText => winit::cursor::CursorIcon::VerticalText,
    CursorIcon::Alias => winit::cursor::CursorIcon::Alias,
    CursorIcon::Copy => winit::cursor::CursorIcon::Copy,
    CursorIcon::NoDrop => winit::cursor::CursorIcon::NoDrop,
    CursorIcon::Grab => winit::cursor::CursorIcon::Grab,
    CursorIcon::Grabbing => winit::cursor::CursorIcon::Grabbing,
    CursorIcon::AllScroll => winit::cursor::CursorIcon::AllScroll,
    CursorIcon::ZoomIn => winit::cursor::CursorIcon::ZoomIn,
    CursorIcon::ZoomOut => winit::cursor::CursorIcon::ZoomOut,
    CursorIcon::EResize => winit::cursor::CursorIcon::EResize,
    CursorIcon::NResize => winit::cursor::CursorIcon::NResize,
    CursorIcon::NeResize => winit::cursor::CursorIcon::NeResize,
    CursorIcon::NwResize => winit::cursor::CursorIcon::NwResize,
    CursorIcon::SResize => winit::cursor::CursorIcon::SResize,
    CursorIcon::SeResize => winit::cursor::CursorIcon::SeResize,
    CursorIcon::SwResize => winit::cursor::CursorIcon::SwResize,
    CursorIcon::WResize => winit::cursor::CursorIcon::WResize,
    CursorIcon::EwResize => winit::cursor::CursorIcon::EwResize,
    CursorIcon::NsResize => winit::cursor::CursorIcon::NsResize,
    CursorIcon::NeswResize => winit::cursor::CursorIcon::NeswResize,
    CursorIcon::NwseResize => winit::cursor::CursorIcon::NwseResize,
    CursorIcon::ColResize => winit::cursor::CursorIcon::ColResize,
    CursorIcon::RowResize => winit::cursor::CursorIcon::RowResize,
    _ => winit::cursor::CursorIcon::Default,
  }
}
