// Copyright 2016-2019 Cargo-Bundle developers <https://github.com/burtonageo/cargo-bundle>
// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use super::{
  super::{debian, gst_plugin, tools_directory},
  write_and_make_executable,
};
use crate::{
  Settings,
  bundle::settings::Arch,
  error::Context,
  utils::{CommandExt, fs_utils, http_utils::download},
};
use std::{
  fs,
  path::{Path, PathBuf},
  process::Command,
};

const LINUXDEPLOY_COMMIT_HASH: &str = "07333c6";

/// Bundles the project.
/// Returns a vector of PathBuf that shows where the AppImage was created.
pub fn bundle_project(settings: &Settings) -> crate::Result<Vec<PathBuf>> {
  // generate the deb binary name
  let appimage_arch: &str = match settings.binary_arch() {
    Arch::X86_64 => "amd64",
    Arch::X86 => "i386",
    Arch::AArch64 => "aarch64",
    Arch::Armhf => "armhf",
    target => {
      return Err(crate::Error::ArchError(format!(
        "Unsupported architecture: {target:?}"
      )));
    }
  };

  let tools_arch = if settings.binary_arch() == Arch::Armhf {
    "armhf"
  } else {
    settings.target().split('-').next().unwrap()
  };

  // Scope every directory this bundler cleans up or writes into to the app
  // being bundled, so bundling one app in a Cargo workspace never deletes
  // the AppImage, AppDir or staging files of another app, and two apps can
  // bundle at the same time (fix #16658). The shared `bundle/appimage`
  // parent directory itself is never removed.
  let product_name = settings.product_name().to_string();
  let appimage_filename = format!(
    "{}_{}_{}.AppImage",
    product_name,
    settings.version_string(),
    appimage_arch
  );
  let paths = appimage_paths(
    settings.project_out_directory(),
    &product_name,
    settings.version_string(),
    appimage_arch,
  );
  let output_path = paths.output_path.clone();
  let intermediate_tools_path = paths.intermediate_tools_path.clone();
  let package_dir = paths.package_dir.clone();

  fs::create_dir_all(&output_path)?;
  for dir in [
    &paths.app_dir_path,
    &paths.intermediate_tools_path,
    &paths.package_dir,
  ] {
    if dir.exists() {
      fs::remove_dir_all(dir)?;
    }
  }
  if paths.appimage_path.exists() {
    fs::remove_file(&paths.appimage_path)?;
  }

  let tools_cache_path = tools_directory(settings.local_tools_directory(), &output_path);

  fs::create_dir_all(&tools_cache_path)?;
  fs::create_dir_all(&intermediate_tools_path)?;

  let linuxdeploy_path = prepare_tools(
    &tools_cache_path,
    &intermediate_tools_path,
    tools_arch,
    settings.log_level() != log::Level::Error,
  )?;

  let main_binary = settings.main_binary()?;

  let mut settings = settings.clone();
  if main_binary.name().contains(' ') {
    let main_binary_path = settings.binary_path(main_binary);
    let project_out_directory = settings.project_out_directory();

    let main_binary_name_kebab = heck::AsKebabCase(main_binary.name()).to_string();
    let new_path = project_out_directory.join(&main_binary_name_kebab);
    fs::copy(main_binary_path, new_path)?;

    let main_binary = settings.main_binary_mut()?;
    main_binary.set_name(main_binary_name_kebab);
  }

  // generate deb_folder structure
  let (data_dir, icons) =
    debian::generate_data(&settings, &package_dir, &settings.deb().desktop_template)
      .with_context(|| "Failed to build data folders and files")?;
  debian::generate_changelog_file(&settings, &data_dir)
    .with_context(|| "Failed to create changelog.gz file")?;
  fs_utils::copy_custom_files(&settings.appimage().files, &data_dir)
    .with_context(|| "Failed to copy custom files")?;

  // The plugin links against GStreamer, which is only deployed into the
  // AppImage by the media framework.
  if settings.appimage().bundle_media_framework {
    if let Some(plugin) = gst_plugin::download(&settings)? {
      fs_utils::copy_file(
        &plugin,
        &data_dir
          .join(gst_plugin::APPIMAGE_PLUGIN_DIR)
          .join(gst_plugin::PLUGIN_FILE_NAME),
      )
      .with_context(|| "Failed to copy the asset GStreamer plugin")?;
    }
  }

  fs::create_dir_all(&output_path)?;
  let app_dir_path = paths.app_dir_path.clone();
  let appimage_path = paths.appimage_path.clone();
  fs_utils::create_dir(&app_dir_path, true)?;

  fs::create_dir_all(&intermediate_tools_path)?;
  let larger_icon = icons
    .iter()
    .filter(|i| i.width == i.height)
    .max_by_key(|i| i.width)
    .expect("couldn't find a square icon to use as AppImage icon");
  let larger_icon_path = larger_icon
    .path
    .strip_prefix(package_dir.join("data"))
    .unwrap()
    .to_string_lossy()
    .to_string();

  log::info!(action = "Bundling"; "{} ({})", appimage_filename, appimage_path.display());

  let app_dir_usr = app_dir_path.join("usr/");
  let app_dir_usr_bin = app_dir_usr.join("bin/");
  let app_dir_usr_lib = app_dir_usr.join("lib/");

  fs_utils::copy_dir(&data_dir.join("usr/"), &app_dir_usr)?;

  // Using create_dir_all for a single dir so we don't get errors if the path already exists
  fs::create_dir_all(&app_dir_usr_bin)?;
  fs::create_dir_all(app_dir_usr_lib)?;

  let search_dirs = [
    match settings.binary_arch() {
      Arch::X86_64 => "/usr/lib/x86_64-linux-gnu/",
      Arch::X86 => "/usr/lib/i386-linux-gnu/",
      Arch::AArch64 => "/usr/lib/aarch64-linux-gnu/",
      Arch::Armhf => "/usr/lib/arm-linux-gnueabihf/",
      _ => unreachable!(),
    },
    "/usr/lib64",
    "/usr/lib",
    "/usr/libexec",
  ];

  for file in [
    "WebKitNetworkProcess",
    "WebKitWebProcess",
    "injected-bundle/libwebkit2gtkinjectedbundle.so",
  ] {
    for source in search_dirs.map(PathBuf::from) {
      // TODO: Check if it's the same dir name on all systems
      let source = source.join("webkit2gtk-4.1").join(file);
      if source.exists() {
        fs_utils::copy_file(
          &source,
          &app_dir_path.join(source.strip_prefix("/").unwrap()),
        )?;
      }
    }
  }

  fs::copy(
    intermediate_tools_path.join(format!("AppRun-{tools_arch}")),
    app_dir_path.join("AppRun"),
  )?;
  fs::copy(
    app_dir_path.join(larger_icon_path),
    app_dir_path.join(format!("{product_name}.png")),
  )?;
  std::os::unix::fs::symlink(format!("{product_name}.png"), app_dir_path.join(".DirIcon"))?;
  std::os::unix::fs::symlink(
    format!("usr/share/applications/{product_name}.desktop"),
    app_dir_path.join(format!("{product_name}.desktop")),
  )?;

  let log_level = match settings.log_level() {
    log::Level::Error => "3",
    log::Level::Warn => "2",
    log::Level::Info => "1",
    _ => "0",
  };

  let mut cmd = Command::new(linuxdeploy_path);
  cmd.env("OUTPUT", &appimage_path);
  cmd.env("ARCH", tools_arch);
  // Looks like the cli arg isn't enough for the updated AppImage output-plugin.
  cmd.env("APPIMAGE_EXTRACT_AND_RUN", "1");
  cmd.args([
    "--appimage-extract-and-run",
    "--verbosity",
    log_level,
    "--appdir",
    &app_dir_path.display().to_string(),
    "--plugin",
    "gtk",
  ]);
  if settings.appimage().bundle_media_framework {
    cmd.args(["--plugin", "gstreamer"]);
  }
  cmd.args(["--output", "appimage"]);

  // Linuxdeploy logs everything into stderr so we have to ignore the output ourselves here
  if settings.log_level() == log::Level::Error {
    log::debug!(action = "Running"; "Command `linuxdeploy {}`", cmd.get_args().map(|arg| arg.to_string_lossy()).fold(String::new(), |acc, arg| format!("{acc} {arg}")));
    if !cmd.output()?.status.success() {
      return Err(crate::Error::GenericError(
        "failed to run linuxdeploy".to_string(),
      ));
    }
  } else {
    cmd.output_ok()?;
  }

  fs::remove_dir_all(&package_dir)?;
  Ok(vec![appimage_path])
}

// returns the linuxdeploy path to keep linuxdeploy_arch contained
fn prepare_tools(
  tools_cache_path: &Path,
  intermediate_tools_path: &Path,
  arch: &str,
  verbose: bool,
) -> crate::Result<PathBuf> {
  let cached_apprun = tools_cache_path.join(format!("AppRun-{arch}"));
  if !cached_apprun.exists() {
    let data = download(&format!(
      "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-{arch}"
    ))?;
    write_and_make_executable(&cached_apprun, &data)?;
  }

  let linuxdeploy_arch = if arch == "i686" { "i386" } else { arch };
  let intermediate_apprun = intermediate_tools_path.join(format!("AppRun-{arch}"));
  fs::copy(&cached_apprun, &intermediate_apprun)?;

  let linuxdeploy_cache = tools_cache_path.join(format!(
    "linuxdeploy-{LINUXDEPLOY_COMMIT_HASH}-{linuxdeploy_arch}"
  ));
  fs::create_dir_all(&linuxdeploy_cache)?;
  let cached_linuxdeploy = linuxdeploy_cache.join(format!(
    "linuxdeploy-{LINUXDEPLOY_COMMIT_HASH}-{linuxdeploy_arch}.AppImage"
  ));
  if !cached_linuxdeploy.exists() {
    let data = download(&format!(
      "https://github.com/tauri-apps/binary-releases/releases/download/linuxdeploy-{LINUXDEPLOY_COMMIT_HASH}/linuxdeploy-{linuxdeploy_arch}.AppImage"
    ))?;
    write_and_make_executable(&cached_linuxdeploy, &data)?;
  }

  let intermediate_linuxdeploy =
    intermediate_tools_path.join(cached_linuxdeploy.file_name().unwrap());
  fs::copy(&cached_linuxdeploy, &intermediate_linuxdeploy)?;

  // Write embedded plugins beside the intermediate linuxdeploy executable.
  for (name, data) in [
    (
      "linuxdeploy-plugin-gtk.sh",
      include_bytes!("./linuxdeploy-plugin-gtk.sh").as_slice(),
    ),
    (
      "linuxdeploy-plugin-gstreamer.sh",
      include_bytes!("./linuxdeploy-plugin-gstreamer.sh").as_slice(),
    ),
  ] {
    write_and_make_executable(&intermediate_tools_path.join(name), data)?;
  }

  // The upstream continuous release has no stable version; separate only by architecture.
  let appimage_cache = tools_cache_path.join(format!("linuxdeploy-plugin-appimage-{arch}"));
  fs::create_dir_all(&appimage_cache)?;
  let cached_appimage = appimage_cache.join("linuxdeploy-plugin-appimage.AppImage");
  if !cached_appimage.exists() {
    // This is optional, linuxdeploy will fall back to its built-in version if the download failed.
    // Since switching to linuxdeploy-07333c6 this shouldn't be necessary anymore, but we keep it here for now just for fun.
    let data = download(&format!(
      "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-{arch}.AppImage"
    ));
    match data {
      Ok(data) => write_and_make_executable(&cached_appimage, &data)?,
      Err(err) => {
        log::error!("Download of AppImage plugin failed. Using older built-in version instead.");
        if verbose {
          log::debug!("{err:?}");
        }
      }
    }
  }

  // Since linuxdeploy is also copied to the intermediate directory, copy the plugin
  // next to it so linuxdeploy can discover and load it.
  if cached_appimage.exists() {
    fs::copy(
      &cached_appimage,
      intermediate_tools_path.join("linuxdeploy-plugin-appimage.AppImage"),
    )?;
  }

  // This should prevent linuxdeploy to be detected by appimage integration tools
  let _ = Command::new("dd")
    .args([
      "if=/dev/zero",
      "bs=1",
      "count=3",
      "seek=8",
      "conv=notrunc",
      &format!("of={}", intermediate_linuxdeploy.display()),
    ])
    .output();

  Ok(intermediate_linuxdeploy)
}

/// Paths used while bundling one app as an AppImage.
///
/// Every path the bundler cleans up or writes into while building is scoped
/// to the app being bundled, so bundling one app in a Cargo workspace never
/// deletes the AppImage, AppDir or staging files of another app, and two
/// apps can bundle at the same time. The shared parent `bundle/appimage`
/// directory itself is never removed.
///
/// This mirrors the deb bundler, which scopes its staging directory to
/// `{product}_{version}_{arch}` inside `bundle/deb`.
struct AppImagePaths {
  output_path: PathBuf,
  app_dir_path: PathBuf,
  appimage_path: PathBuf,
  intermediate_tools_path: PathBuf,
  package_dir: PathBuf,
}

fn appimage_paths(
  project_out_directory: &Path,
  product_name: &str,
  version: &str,
  appimage_arch: &str,
) -> AppImagePaths {
  let output_path = project_out_directory.join("bundle/appimage");
  let package_base_name = format!("{product_name}_{version}_{appimage_arch}");
  AppImagePaths {
    app_dir_path: output_path.join(format!("{product_name}.AppDir")),
    appimage_path: output_path.join(format!("{package_base_name}.AppImage")),
    intermediate_tools_path: output_path.join(format!("tools-{product_name}")),
    package_dir: project_out_directory
      .join("bundle/appimage_deb")
      .join(&package_base_name),
    output_path,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn appimage_paths_are_scoped_per_app() {
    let out = Path::new("/work/target/release");
    let a = appimage_paths(out, "A", "0.1.0", "amd64");
    let b = appimage_paths(out, "B", "0.1.0", "amd64");

    // The shared parent is the same, but nothing cleaned up or written
    // during a build is shared between apps.
    assert_eq!(a.output_path, b.output_path);
    assert_ne!(a.app_dir_path, b.app_dir_path);
    assert_ne!(a.appimage_path, b.appimage_path);
    assert_ne!(a.intermediate_tools_path, b.intermediate_tools_path);
    assert_ne!(a.package_dir, b.package_dir);

    // Cleanup targets are strictly below the shared output directory, so
    // removing them can never delete another app's output.
    for path in [
      &a.app_dir_path,
      &a.appimage_path,
      &a.intermediate_tools_path,
    ] {
      assert!(path.starts_with(&a.output_path));
      assert_ne!(path, &a.output_path);
    }
    assert!(a.package_dir.starts_with(out.join("bundle/appimage_deb")));

    assert_eq!(a.app_dir_path, out.join("bundle/appimage/A.AppDir"));
    assert_eq!(
      a.appimage_path,
      out.join("bundle/appimage/A_0.1.0_amd64.AppImage")
    );
    assert_eq!(
      a.intermediate_tools_path,
      out.join("bundle/appimage/tools-A")
    );
    assert_eq!(a.package_dir, out.join("bundle/appimage_deb/A_0.1.0_amd64"));
  }

  #[test]
  fn appimage_paths_differ_across_versions() {
    let out = Path::new("/work/target/release");
    let v1 = appimage_paths(out, "A", "0.1.0", "amd64");
    let v2 = appimage_paths(out, "A", "0.2.0", "amd64");

    assert_ne!(v1.appimage_path, v2.appimage_path);
    assert_ne!(v1.package_dir, v2.package_dir);
    // The AppDir and tools directory are per product, not per version.
    assert_eq!(v1.app_dir_path, v2.app_dir_path);
    assert_eq!(v1.intermediate_tools_path, v2.intermediate_tools_path);
  }
}
