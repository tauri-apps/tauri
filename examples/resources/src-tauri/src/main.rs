// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tauri::Manager;

#[tauri::command]
fn read_to_string(path: &str) -> String {
  std::fs::read_to_string(path).unwrap_or_default()
}

// The CEF runtime wins when both are enabled (`--all-features`); mark wry as used
// so the `unused_dependencies` lint does not fire.
#[cfg(all(feature = "wry", feature = "cef"))]
use tauri_runtime_wry as _;

#[cfg_attr(feature = "cef", tauri_runtime_cef::cef_entry_point)]
fn main() {
  #[cfg(feature = "cef")]
  let builder = tauri::Builder::default().runtime(tauri_runtime_cef::Cef::default());
  #[cfg(not(feature = "cef"))]
  let builder = tauri::Builder::default().runtime(tauri_runtime_wry::Wry::default());

  builder
    .setup(move |app| {
      let path = app
        .path()
        .resolve("assets/index.js", tauri::path::BaseDirectory::Resource)
        .unwrap();

      let content = std::fs::read_to_string(&path).unwrap();

      println!("Resource `assets/index.js` path: {}", path.display());
      println!("Resource `assets/index.js` content:\n{content}\n");

      Ok(())
    })
    .invoke_handler(tauri::generate_handler![read_to_string])
    .run(tauri::generate_context!())
    .expect("error while running tauri application");
}
