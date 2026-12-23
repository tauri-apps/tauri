// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::process::Command;

#[test]
fn commands_fail_without_panicking_outside_a_project() {
  let temp_dir = tempfile::tempdir().unwrap();

  for command in ["build", "dev", "bundle", "icon"] {
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-tauri"))
      .arg(command)
      .current_dir(temp_dir.path())
      .env_remove("TAURI_APP_PATH")
      .output()
      .expect("failed to run cargo-tauri");
    let stderr = String::from_utf8_lossy(&output.stderr);

    // a panic exits with 101, or aborts in release builds
    assert_eq!(output.status.code(), Some(1), "`{command}`: {stderr}");
    assert!(
      stderr.contains("Couldn't recognize the current folder as a Tauri project"),
      "`{command}`: {stderr}"
    );
  }
}
