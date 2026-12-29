// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

// The benchmark can't use this or we can't measure the command time
// #![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[tauri::command]
fn app_completed_successfully() {
  std::process::exit(0);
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
    .invoke_handler(tauri::generate_handler![app_completed_successfully])
    .run(tauri::generate_context!())
    .expect("error while running tauri application");
}
