// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{
  fs,
  path::{Path, PathBuf},
};

use crate::Settings;

mod linuxdeploy;
mod sharun;

// TODO: Consider auto fallback to linuxdeploy on unsupported systems.
// TODO: Consider automatically using sharun on arch
pub fn bundle_project(settings: &Settings) -> crate::Result<Vec<PathBuf>> {
  if std::env::var("TAURI_BUNDLER_NEW_APPIMAGE_FORMAT").is_ok_and(|v| v == "true" || v == "1")
    || settings.appimage().use_new_format
  {
    sharun::bundle_project(settings)
  } else {
    linuxdeploy::bundle_project(settings)
  }
}

fn write_and_make_executable(path: &Path, data: &[u8]) -> std::io::Result<()> {
  use std::os::unix::fs::PermissionsExt;

  fs::write(path, data)?;
  fs::set_permissions(path, fs::Permissions::from_mode(0o770))?;

  Ok(())
}
