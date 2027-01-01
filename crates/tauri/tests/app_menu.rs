// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() -> tauri::Result<()> {
  use std::sync::mpsc::{TryRecvError, channel};
  use tauri::{
    WebviewWindowBuilder,
    menu::{Menu, MenuItemBuilder, Submenu},
    test::mock_app,
  };

  let app = mock_app();
  // Only the first menu's handler owns the sender once this block ends.
  let (tx, rx) = channel();
  {
    let item = MenuItemBuilder::new("Open")
      .handler(move |_, _| tx.send(()).unwrap())
      .build(&app)?;
    let file = Submenu::with_items(&app, "File", true, &[&item])?;
    app.set_menu(Menu::with_id_and_items(&app, "first", &[&file])?)?;
  }
  let window = WebviewWindowBuilder::new(&app, "main", Default::default()).build()?;
  assert_eq!(window.menu().unwrap().id().as_ref(), "first");
  assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));

  let custom = Menu::with_id(&app, "custom")?;
  let other = WebviewWindowBuilder::new(&app, "other", Default::default())
    .menu(custom.clone())
    .build()?;

  let second = Menu::with_id(&app, "second")?;
  app.set_menu(second.clone())?;
  assert_eq!(rx.try_recv(), Err(TryRecvError::Disconnected));
  assert_eq!(window.menu().unwrap().id(), second.id());
  assert_eq!(other.menu().unwrap().id(), custom.id());

  app.remove_menu()?;
  assert!(window.menu().is_none());
  assert_eq!(other.menu().unwrap().id(), custom.id());
  Ok(())
}
