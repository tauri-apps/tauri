// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Tauri desktop application examples.
//!
//! Run with `cargo run --example <name>` (wry runtime, the default)
//! or `cargo run --example <name> --features cef` (CEF runtime).

// The runtime crates are only used by the examples, mark them as used for the lib target
// so the `unused_dependencies` lint does not fire.
#[cfg(feature = "cef")]
use tauri_runtime_cef as _;
#[cfg(feature = "wry")]
use tauri_runtime_wry as _;
