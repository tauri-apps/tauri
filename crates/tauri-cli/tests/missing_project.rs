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

#[test]
fn bundle_fails_without_panicking_when_the_app_has_no_version() {
  let temp_dir = tempfile::tempdir().unwrap();
  let app_dir = temp_dir.path();
  std::fs::create_dir(app_dir.join("src")).unwrap();
  std::fs::write(app_dir.join("src/main.rs"), "fn main() {}").unwrap();
  std::fs::write(
    app_dir.join("Cargo.toml"),
    "[package]\nname = \"app\"\nedition = \"2021\"\n",
  )
  .unwrap();
  std::fs::write(
    app_dir.join("tauri.conf.json"),
    r#"{ "identifier": "com.example.app" }"#,
  )
  .unwrap();

  let output = Command::new(env!("CARGO_BIN_EXE_cargo-tauri"))
    .arg("bundle")
    .current_dir(app_dir)
    .env_remove("TAURI_APP_PATH")
    .output()
    .expect("failed to run cargo-tauri");
  let stderr = String::from_utf8_lossy(&output.stderr);

  assert_eq!(output.status.code(), Some(1), "{stderr}");
  assert!(stderr.contains("The app version is not set"), "{stderr}");
}
