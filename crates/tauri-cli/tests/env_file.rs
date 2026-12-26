// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{fs, process::Command};

const CLI: &str = env!("CARGO_BIN_EXE_cargo-tauri");

#[test]
fn env_files_reach_hooks_before_changing_directories() {
  let dir = tempfile::tempdir().unwrap();
  let app = dir.path().join("src-tauri");
  fs::create_dir_all(app.join("src")).unwrap();
  fs::write(app.join("src/main.rs"), "fn main() {}").unwrap();
  fs::write(
    app.join("Cargo.toml"),
    "[package]\nname = 'demo'\nversion = '0.1.0'\nedition = '2021'\n",
  )
  .unwrap();
  // Stop in the hook to avoid building, packaging or launching the app.
  let hook = if cfg!(windows) {
    "echo %FROM_FILE%:%OVERRIDE%:%INHERITED%:%UNREQUESTED% & exit /b 47"
  } else {
    "echo \"$FROM_FILE:$OVERRIDE:$INHERITED:$UNREQUESTED\"; exit 47"
  };
  fs::write(
    app.join("tauri.conf.json"),
    serde_json::json!({
      "identifier": "org.example.demo",
      "build": {
        "beforeDevCommand": { "script": hook, "wait": true },
        "beforeBuildCommand": hook,
        "beforeBundleCommand": hook
      },
      "bundle": { "active": true, "targets": "all" }
    })
    .to_string(),
  )
  .unwrap();
  fs::write(dir.path().join(".env"), "UNREQUESTED=implicit").unwrap();
  fs::write(
    dir.path().join("base.env"),
    "FROM_FILE=base\nOVERRIDE=old\n",
  )
  .unwrap();
  fs::write(
    dir.path().join("local.env"),
    "OVERRIDE=new\nINHERITED=file\n",
  )
  .unwrap();

  let command = |name: &str| {
    let mut cli = Command::new(CLI);
    cli
      .current_dir(dir.path())
      .env_remove("TAURI_APP_PATH")
      .env_remove("TAURI_FRONTEND_PATH")
      .env_remove("FROM_FILE")
      .env_remove("OVERRIDE")
      .env_remove("UNREQUESTED")
      .env_remove("TAURI_CLI_PORT")
      .env("INHERITED", "parent")
      .args([name, "--env-file", "base.env", "--env-file=local.env"]);
    cli
  };
  for name in ["dev", "build", "bundle"] {
    let output = command(name).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success(), "{name}: {output:?}");
    assert!(
      String::from_utf8_lossy(&output.stderr).contains("exit code 47"),
      "{name}: {output:?}"
    );
    assert!(stdout.contains("base:new:parent:"), "{name}: {output:?}");
    assert!(!stdout.contains("implicit"), "{name}: {output:?}");
  }

  // Clap must see file values before dispatch, while explicit flags still win.
  fs::write(dir.path().join("local.env"), "TAURI_CLI_PORT=invalid").unwrap();
  let output = command("dev").output().unwrap();
  assert_eq!(output.status.code(), Some(2), "{output:?}");
  assert!(
    String::from_utf8_lossy(&output.stderr).contains("--port"),
    "{output:?}"
  );
  let output = command("dev").args(["--port", "1430"]).output().unwrap();
  assert!(
    String::from_utf8_lossy(&output.stderr).contains("exit code 47"),
    "{output:?}"
  );
}

#[test]
fn missing_env_file_is_reported_before_project_discovery() {
  let dir = tempfile::tempdir().unwrap();
  let output = Command::new(CLI)
    .current_dir(dir.path())
    .args(["build", "--env-file", "missing.env"])
    .output()
    .unwrap();
  assert!(!output.status.success());
  assert!(
    String::from_utf8_lossy(&output.stderr).contains("missing.env"),
    "{output:?}"
  );
}
