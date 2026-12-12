// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Policy tests for the default MSI template. The app the installer launches
//! after install or update must go through the desktop shell, so it does not
//! inherit Windows Installer's redirection trust and can traverse symlinks and
//! junctions created by the user (os error 448). See tauri#16642.
//!
//! They live outside the `msi` module because that module is only compiled on
//! Windows, and the template and the launch script are platform-independent.

use handlebars::{Handlebars, to_json};
use std::collections::BTreeMap;

const MAIN_WXS: &str = include_str!("../src/bundle/windows/msi/main.wxs");
const LAUNCH_SCRIPT: &str = include_str!("../src/bundle/windows/msi/launch-app.ps1");

#[test]
fn launch_application_goes_through_the_desktop_shell() {
  let mut handlebars = Handlebars::new();
  handlebars.register_escape_fn(handlebars::no_escape);
  handlebars
    .register_template_string("main.wxs", MAIN_WXS)
    .unwrap();
  let rendered = handlebars
    .render("main.wxs", &to_json(BTreeMap::<String, String>::new()))
    .unwrap();

  // The launch script ships with the app and the custom action runs it...
  assert!(rendered.contains(r#"Source="launch-app.ps1""#));
  assert!(rendered.contains("launch-app.ps1 -AppPath"));
  // ...instead of creating the process from msiexec via a FileKey custom action.
  assert!(!rendered.contains(r#"FileKey="Path""#));
}

#[test]
fn launch_script_falls_back_to_a_direct_launch() {
  // Shell launch (ExecInExplorer pattern) with a direct-launch fallback for
  // when no interactive shell is running.
  assert!(LAUNCH_SCRIPT.contains("ShellExecute"));
  assert!(LAUNCH_SCRIPT.contains("Start-Process"));
}
