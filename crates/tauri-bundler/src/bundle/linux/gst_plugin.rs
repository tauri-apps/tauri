// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Resolves the GStreamer plugin for having `asset://` work for audio/video.

use super::tools_directory;
use crate::{Settings, error::ErrorExt};
use std::{
  fs,
  path::{Path, PathBuf},
};

/// File name of the GStreamer plugin
pub const PLUGIN_FILE_NAME: &str = "libgsttauriasset.so";

/// Prebuilt plugins, see `gst-plugin/README.md` for where they come from.
const PLUGIN_X86_64: &[u8] = include_bytes!("gst-plugin/libgsttauriasset-x86_64.so");
const PLUGIN_AARCH64: &[u8] = include_bytes!("gst-plugin/libgsttauriasset-aarch64.so");

/// Directory the plugin is installed to, relative to the bundle root.
///
/// This is a private per-app directory rather than the system-wide
/// `gstreamer-1.0` one, so that bundles cannot collide with distribution
/// packages or with each other. GStreamer only scans directories listed in
/// `GST_PLUGIN_PATH`, which the Tauri runtime points here on startup.
pub fn plugin_dir(product_name: &str) -> PathBuf {
  Path::new("usr/lib")
    .join(product_name)
    .join("gstreamer-1.0")
}

/// Directory the plugin is installed to inside the AppImage's AppDir.
///
/// The media framework's AppRun hook points `GST_PLUGIN_PATH_1_0` here, which
/// GStreamer reads before `GST_PLUGIN_PATH`, so the per-app directory used by
/// deb/rpm would never be scanned inside an AppImage.
pub const APPIMAGE_PLUGIN_DIR: &str = "usr/lib/gstreamer-1.0";

/// Directory the plugin for `arch` is written to, inside the tools directory.
///
/// The plugin is stored under [`PLUGIN_FILE_NAME`] in a directory of its own,
/// so GStreamer can load it straight from here. The Tauri runtime does that
/// for development binaries, see the lookup in `crates/tauri/src/app.rs`.
pub fn cache_dir(tools_path: &Path, arch: &str) -> PathBuf {
  tools_path.join("gstreamer-1.0").join(arch)
}

/// Writes the embedded plugin for the target architecture to the tools
/// directory, alongside the AppImage tooling.
///
/// Returns `None` when no prebuilt plugin exists for the target architecture.
/// An existing copy is only rewritten when it differs from the embedded one.
pub fn extract(settings: &Settings) -> crate::Result<Option<PathBuf>> {
  extract_for_target(
    settings.target(),
    &tools_directory(
      settings.local_tools_directory(),
      settings.project_out_directory(),
    ),
  )
}

/// Writes the embedded plugin for the `target` triple to `tools_path`.
///
/// Same as [`extract`] for callers that don't have bundler [`Settings`].
pub fn extract_for_target(target: &str, tools_path: &Path) -> crate::Result<Option<PathBuf>> {
  let (arch, data) = if target.starts_with("x86_64") {
    ("x86_64", PLUGIN_X86_64)
  } else if target.starts_with("aarch64") {
    ("aarch64", PLUGIN_AARCH64)
  } else {
    log::warn!(
      "no prebuilt asset GStreamer plugin for {target}, audio and video over `asset://` will not work"
    );
    return Ok(None);
  };

  let cache_dir = cache_dir(tools_path, arch);
  fs::create_dir_all(&cache_dir).fs_context(
    "failed to create the asset GStreamer plugin directory",
    cache_dir.clone(),
  )?;

  let plugin = cache_dir.join(PLUGIN_FILE_NAME);
  if fs::read(&plugin).ok().as_deref() != Some(data) {
    fs::write(&plugin, data)
      .fs_context("failed to save the asset GStreamer plugin", plugin.clone())?;
  }

  Ok(Some(plugin))
}
