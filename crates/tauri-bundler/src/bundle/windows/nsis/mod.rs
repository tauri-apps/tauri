// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use crate::{
  Error, Settings,
  bundle::{
    settings::Arch,
    windows::{
      sign::{should_sign, sign_command, try_sign},
      util::{
        NSIS_OUTPUT_FOLDER_NAME, NSIS_UPDATER_OUTPUT_FOLDER_NAME, download_webview2_bootstrapper,
        download_webview2_offline_installer, tools_directory, vc_runtime_dlls,
      },
    },
  },
  error::{ErrorExt, bail},
  utils::{
    CommandExt,
    http_utils::{HashAlgorithm, download_and_verify, extract_zip, verify_file_hash},
  },
};
use tauri_utils::display_path;

use crate::error::Context;
use aho_corasick::{AhoCorasick, AhoCorasickKind};
use handlebars::{Handlebars, to_json};
use tauri_utils::config::{
  NSISInstallerMode, NsisCompression, NsisInstallerTarget, WebviewInstallMode,
};

use std::{
  collections::BTreeMap,
  fs,
  path::{Path, PathBuf},
  process::Command,
};

struct NsisToolchain {
  compiler_path: PathBuf,
  resource_path: PathBuf,
}

impl NsisToolchain {
  #[cfg(target_os = "windows")]
  const COMPILER_NAME: &str = "makensis.exe";
  #[cfg(not(target_os = "windows"))]
  const COMPILER_NAME: &str = "makensis";

  fn detect() -> crate::Result<Self> {
    let custom_nsis_directory = std::env::var_os("NSIS_PATH").map(PathBuf::from);
    let compiler_path = match custom_nsis_directory {
      Some(path) => path.join(Self::COMPILER_NAME),
      None => which::which(Self::COMPILER_NAME)?,
    };

    Self::new(compiler_path)
  }

  #[cfg(target_os = "windows")]
  fn get_or_download(tauri_tools_path: &Path) -> crate::Result<Self> {
    let nsis_toolset_path = tauri_tools_path.join(NSIS_CACHE_DIRECTORY);

    if !nsis_toolset_path.exists() || !verify_nsis_exe(&nsis_toolset_path) {
      let _ = fs::remove_dir_all(&nsis_toolset_path);
      get_and_extract_nsis(&nsis_toolset_path, tauri_tools_path)?;
    }

    Self::new(nsis_toolset_path.join(Self::COMPILER_NAME))
  }

  fn new(compiler_path: PathBuf) -> crate::Result<Self> {
    // Resolve symlinks, including Homebrew's, before invoking the compiler.
    let compiler_path = dunce::canonicalize(&compiler_path)
      .fs_context("failed to resolve NSIS compiler", compiler_path)?;

    #[cfg(target_os = "windows")]
    let resource_path = compiler_path
      .parent()
      .context("missing NSIS compiler directory")?
      .to_path_buf();
    #[cfg(target_os = "linux")]
    let resource_path = PathBuf::from("/usr/share/nsis");
    #[cfg(target_os = "macos")]
    let resource_path = {
      // Homebrew installs bin/makensis and share/nsis under the same prefix.
      // The compiler symlink has already been resolved above.
      let bin_folder = compiler_path.parent().context("missing makensis parent")?;
      let root_folder = bin_folder.parent().context("missing makensis root")?;
      root_folder.join("share").join("nsis")
    };

    let resource_path = std::path::absolute(&resource_path)
      .fs_context("failed to resolve NSIS resources", resource_path)?;

    Ok(Self {
      compiler_path,
      resource_path,
    })
  }
}

struct NsisPlugin {
  name: &'static str,
  filename: &'static str,
  version: &'static str,
  url: &'static str,
  sha256: &'static str,
  dll_sha256: &'static [(&'static str, &'static str)],
}

impl NsisPlugin {
  fn is_cache_valid(&self, directory: &Path) -> bool {
    self.dll_sha256.iter().all(|(target, hash)| {
      let path = directory.join(target).join(self.filename);
      verify_file_hash(path, hash, HashAlgorithm::Sha256).is_ok()
    })
  }
}

const NSIS_PLUGINS: &[NsisPlugin] = &[NsisPlugin {
  name: "nsis_tauri_utils",
  filename: "nsis_tauri_utils.dll",
  version: "0.6.1",
  url: "https://github.com/tauri-apps/nsis-tauri-utils/releases/download/nsis_tauri_utils-v0.6.1/nsis_tauri_utils.zip",
  sha256: "83AEDE92017AC290A7F2BD606B01950CAB2C0E88093D5F2DC9D2AE83BD94DB96",
  dll_sha256: &[
    (
      "x86-unicode",
      "FC918620B9B0CF5166BF2D341E961C60A10B27161F668225E6BFF41E5371A8B9",
    ),
    (
      "x86-ansi",
      "F4987CF181A1B52DCDCE0FC0CE5E1674BEE9B6D10BDA9BFD69E136B36D517014",
    ),
    (
      "amd64-unicode",
      "5DC24F5CEB783D7E90BFBE62548CFBB059B1CB9AD7618CBDBFA28FA5D3B992D6",
    ),
  ],
}];

// NSIS toolchain cache directory, download URL, and checksums.
#[cfg(target_os = "windows")]
const NSIS_CACHE_DIRECTORY: &str = "NSIS-3.13";
#[cfg(target_os = "windows")]
const NSIS_URL: &str =
  "https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip";
#[cfg(target_os = "windows")]
const NSIS_SHA1: &str = "DB14F8AF2EA346B786C6AE19343F61AAF5E09B8E";
#[cfg(target_os = "windows")]
const NSIS_EXE_SHA1: &str = "6D45D4E8CCF18FE1FDAC9164058F356102A2ECF2";

/// Files included by `installer.nsi`, copied next to it as-is,
/// preserving the directory structure.
///
/// Unlike `installer.nsi` these are not handlebars templates.
const NSIS_TEMPLATE_INCLUDES: include_dir::Dir<'_> =
  include_dir::include_dir!("$CARGO_MANIFEST_DIR/src/bundle/windows/nsis/includes");

/// Runs all of the commands to build the NSIS installer.
/// Returns a vector of PathBuf that shows where the NSIS installer was created.
pub fn bundle_project(settings: &Settings, updater: bool) -> crate::Result<Vec<PathBuf>> {
  let tauri_tools_path = tools_directory(settings)?;

  let toolchain = NsisToolchain::detect();
  #[cfg(target_os = "windows")]
  let toolchain = toolchain.or_else(|_| NsisToolchain::get_or_download(&tauri_tools_path));
  let toolchain = toolchain?;

  let additional_plugins_paths = prepare_nsis_plugins(&tauri_tools_path)?;

  build_nsis_app_installer(
    settings,
    &toolchain,
    &additional_plugins_paths,
    &tauri_tools_path,
    updater,
  )
}

#[cfg(target_os = "windows")]
fn verify_nsis_exe(nsis_toolset_path: &Path) -> bool {
  if let Err(e) = verify_file_hash(
    nsis_toolset_path.join("NSIS.exe"),
    NSIS_EXE_SHA1,
    HashAlgorithm::Sha1,
  ) {
    let status = if matches!(e, Error::HashError) {
      "outdated"
    } else {
      "missing"
    };
    log::warn!("NSIS.exe is {status}. Recreating it.");
    return false;
  }

  true
}

// Gets NSIS and verifies the download via Sha1
#[cfg(target_os = "windows")]
fn get_and_extract_nsis(nsis_toolset_path: &Path, tauri_tools_path: &Path) -> crate::Result<()> {
  let data = download_and_verify(NSIS_URL, NSIS_SHA1, HashAlgorithm::Sha1)?;
  log::info!("extracting NSIS");
  crate::utils::http_utils::extract_zip(&data, tauri_tools_path)?;
  fs::rename(tauri_tools_path.join("nsis-3.13"), nsis_toolset_path)?;

  Ok(())
}

fn prepare_nsis_plugins(tauri_tools_path: &Path) -> crate::Result<Vec<PathBuf>> {
  let prepare_plugin = |plugin: &NsisPlugin| -> crate::Result<PathBuf> {
    let directory = tauri_tools_path
      .join("NSIS-plugins")
      .join(format!("{}-{}", plugin.name, plugin.version));
    let plugins_directory = directory.join("Plugins");
    if !plugin.is_cache_valid(&plugins_directory) {
      let data = download_and_verify(plugin.url, plugin.sha256, HashAlgorithm::Sha256)?;
      extract_zip(&data, &directory)?;
    }
    Ok(plugins_directory)
  };

  NSIS_PLUGINS.iter().map(prepare_plugin).collect()
}

fn try_add_numeric_build_number(version_str: &str) -> crate::Result<String> {
  let version = semver::Version::parse(version_str)
    .map_err(|error| Error::GenericError(format!("invalid app version: {error}")))?;
  if !version.build.is_empty() {
    let build = version.build.parse::<u64>();
    if build.is_ok() {
      return Ok(format!(
        "{}.{}.{}.{}",
        version.major, version.minor, version.patch, version.build
      ));
    } else {
      log::warn!(
        "Unable to parse version build metadata. Numeric value expected, received: `{}`. This will be replaced with `0` in `VIProductVersion` because Windows requires this field to be numeric.",
        version.build
      );
    }
  }

  Ok(format!(
    "{}.{}.{}.0",
    version.major, version.minor, version.patch,
  ))
}

fn copy_nsis_plugins_for_signing(
  toolchain: &NsisToolchain,
  additional_plugins_paths: &[PathBuf],
  output_path: &Path,
  plugin_target: &str,
) -> crate::Result<PathBuf> {
  let plugins_path = output_path.join("Plugins");

  // copy system plugins (we don't want to modify system installed DLLs, and on some systems there will even be permission errors if we try)
  crate::utils::fs_utils::copy_dir(
    &toolchain.resource_path.join("Plugins").join(plugin_target),
    &plugins_path.join(plugin_target),
  )
  .context("failed to copy system NSIS Plugins folder to local copy")?;

  // Copy downloaded plugins only when signing, leaving cached DLLs untouched.
  for directory in additional_plugins_paths {
    crate::utils::fs_utils::copy_dir(directory, &plugins_path.join(plugin_target))
      .context("failed to copy additional NSIS Plugins folder to local copy")?;
  }
  Ok(plugins_path)
}

fn build_nsis_app_installer(
  settings: &Settings,
  toolchain: &NsisToolchain,
  additional_plugins_paths: &[PathBuf],
  tauri_tools_path: &Path,
  updater: bool,
) -> crate::Result<Vec<PathBuf>> {
  let installer_target = settings
    .windows()
    .nsis
    .as_ref()
    .map(|nsis| nsis.installer_target)
    .unwrap_or_default();

  let plugin_target = installer_target.as_str();

  let additional_plugins_paths: Vec<_> = additional_plugins_paths
    .iter()
    .map(|path| path.join(plugin_target))
    .collect();

  let arch = match settings.binary_arch() {
    Arch::X86_64 => "x64",
    Arch::X86 => "x86",
    Arch::AArch64 => "arm64",
    target => {
      return Err(crate::Error::ArchError(format!(
        "unsupported architecture: {target:?}"
      )));
    }
  };

  log::info!("Target: {}", arch);

  let output_path = settings.project_out_directory().join("nsis").join(arch);
  if output_path.exists() {
    fs::remove_dir_all(&output_path)?;
  }
  fs::create_dir_all(&output_path)?;

  // Copy DLLs before signing so cached and system plugins remain unchanged.
  let plugins_to_sign_path = if settings.windows().can_sign() && !settings.no_sign() {
    Some(copy_nsis_plugins_for_signing(
      toolchain,
      &additional_plugins_paths,
      &output_path,
      plugin_target,
    )?)
  } else {
    None
  };

  let mut data = BTreeMap::new();

  let bundle_id = settings.bundle_identifier();
  let manufacturer = settings
    .publisher()
    .unwrap_or_else(|| bundle_id.split('.').nth(1).unwrap_or(bundle_id));

  // See the compatibility note below for this legacy template variable.
  let additional_plugins_path = plugins_to_sign_path
    .as_ref()
    .map(|p| p.join(plugin_target))
    .or_else(|| additional_plugins_paths.first().cloned());

  let additional_plugins_paths = plugins_to_sign_path
    .is_none()
    .then_some(additional_plugins_paths.as_slice());

  data.insert(
    "additional_plugins_paths",
    to_json(additional_plugins_paths),
  );

  // TODO: remove in v3
  // Preserve the existing template variable for custom installer templates.
  // Previous cache layout:
  //   NSIS/
  //     Plugins/
  //       x86-unicode/
  //         additional/                 <- previous variable value
  //           nsis_tauri_utils.dll
  // Current cache layout:
  //   NSIS-plugins/
  //     <name>-<version>/
  //       Plugins/
  //         <target>/                   <- variable value when unsigned (first plugin)
  //           <filename>
  // Build-local layout when signing:
  //   Plugins/
  //     <target>/                       <- variable value when signing
  //       <built-in and downloaded DLLs>
  // Unsigned compatibility assumes a single downloaded plugin; adding or
  // reordering plugins can break templates using this variable.
  data.insert("additional_plugins_path", to_json(additional_plugins_path));

  if let Some(plugin_copy_path) = &plugins_to_sign_path {
    data.insert(
      "signed_plugins_path",
      to_json(plugin_copy_path.join(plugin_target)),
    );
  }

  if let Some(tauri_dir) = settings.tauri_dir() {
    data.insert(
      "tauri_dir",
      to_json(dunce::canonicalize(tauri_dir).fs_context(
        "failed to resolve the tauri directory",
        tauri_dir.to_path_buf(),
      )?),
    );
  }

  data.insert("arch", to_json(arch));
  data.insert("installer_target", to_json(plugin_target));
  data.insert(
    "unicode",
    to_json(installer_target != NsisInstallerTarget::X86Ansi),
  );
  data.insert("bundle_id", to_json(bundle_id));
  data.insert("manufacturer", to_json(manufacturer));
  data.insert("product_name", to_json(settings.product_name()));
  data.insert("short_description", to_json(settings.short_description()));
  data.insert(
    "homepage",
    to_json(settings.homepage_url().unwrap_or_default()),
  );
  data.insert(
    "long_description",
    to_json(settings.long_description().unwrap_or_default()),
  );
  data.insert("copyright", to_json(settings.copyright_string()));

  if settings.windows().can_sign() {
    if settings.no_sign() {
      log::warn!("Skipping signing for NSIS uninstaller due to --no-sign flag.");
    } else {
      let sign_cmd = format!("{:?}", sign_command("%1", &settings.sign_params())?);
      data.insert("uninstaller_sign_cmd", to_json(sign_cmd));
    }
  }

  let version = settings.version_string();
  data.insert("version", to_json(version));
  data.insert(
    "version_with_build",
    to_json(try_add_numeric_build_number(version)?),
  );

  data.insert(
    "allow_downgrades",
    to_json(settings.windows().allow_downgrades),
  );

  if let Some(license_file) = settings.license_file() {
    let license_file = dunce::canonicalize(&license_file)
      .fs_context("failed to resolve `bundle > licenseFile`", license_file)?;
    let license_file_with_bom = output_path.join("license_file");
    let content = std::fs::read(license_file)?;
    write_utf8_with_bom(&license_file_with_bom, content)?;
    data.insert("license", to_json(license_file_with_bom));
  }

  let nsis = settings.windows().nsis.as_ref();

  let custom_template_path = nsis.as_ref().and_then(|n| n.template.clone());

  let install_mode = nsis
    .as_ref()
    .map(|n| n.install_mode)
    .unwrap_or(NSISInstallerMode::CurrentUser);

  if let Some(nsis) = nsis {
    if let Some(installer_icon) = &nsis.installer_icon {
      data.insert(
        "installer_icon",
        to_json(dunce::canonicalize(installer_icon).fs_context(
          "failed to resolve `bundle > windows > nsis > installerIcon`",
          installer_icon.to_owned(),
        )?),
      );
    }

    if let Some(header_image) = &nsis.header_image {
      data.insert(
        "header_image",
        to_json(dunce::canonicalize(header_image).fs_context(
          "failed to resolve `bundle > windows > nsis > headerImage`",
          header_image.to_owned(),
        )?),
      );
    }

    if let Some(sidebar_image) = &nsis.sidebar_image {
      data.insert(
        "sidebar_image",
        to_json(dunce::canonicalize(sidebar_image).fs_context(
          "failed to resolve `bundle > windows > nsis > sidebarImage`",
          sidebar_image.to_owned(),
        )?),
      );
    }

    if let Some(uninstaller_icon) = &nsis.uninstaller_icon {
      data.insert(
        "uninstaller_icon",
        to_json(dunce::canonicalize(uninstaller_icon).fs_context(
          "failed to resolve `bundle > windows > nsis > uninstallerIcon`",
          uninstaller_icon.to_owned(),
        )?),
      );
    }

    if let Some(uninstaller_header_image) = &nsis.uninstaller_header_image {
      data.insert(
        "uninstaller_header_image",
        to_json(dunce::canonicalize(uninstaller_header_image).fs_context(
          "failed to resolve `bundle > windows > nsis > uninstallerHeaderImage`",
          uninstaller_header_image.to_owned(),
        )?),
      );
    }

    if let Some(installer_hooks) = &nsis.installer_hooks {
      let installer_hooks = dunce::canonicalize(installer_hooks).fs_context(
        "failed to resolve `bundle > windows > nsis > installerHooks`",
        installer_hooks.to_owned(),
      )?;
      data.insert("installer_hooks", to_json(installer_hooks));
    }

    if let Some(start_menu_folder) = &nsis.start_menu_folder {
      data.insert("start_menu_folder", to_json(start_menu_folder));
    }
    #[allow(deprecated)]
    if let Some(minimum_webview2_version) = nsis
      .minimum_webview2_version
      .as_ref()
      .or_else(|| settings.windows().minimum_webview2_version.as_ref())
    {
      data.insert(
        "minimum_webview2_version",
        to_json(minimum_webview2_version),
      );
    }
  }

  let compression = settings
    .windows()
    .nsis
    .as_ref()
    .map(|n| n.compression)
    .unwrap_or_default();
  data.insert(
    "compression",
    to_json(match compression {
      NsisCompression::Zlib => "zlib",
      NsisCompression::Bzip2 => "bzip2",
      NsisCompression::Lzma => "lzma",
      NsisCompression::None => "none",
    }),
  );

  data.insert(
    "install_mode",
    to_json(match install_mode {
      NSISInstallerMode::CurrentUser => "currentUser",
      NSISInstallerMode::PerMachine => "perMachine",
      NSISInstallerMode::Both => "both",
    }),
  );

  let languages = nsis
    .and_then(|nsis| nsis.languages.clone())
    .unwrap_or_else(|| vec!["English".into()]);
  data.insert(
    "languages",
    to_json(
      languages
        .iter()
        .map(|language| nsis_language_name(language))
        .collect::<Vec<_>>(),
    ),
  );

  data.insert(
    "display_language_selector",
    to_json(
      nsis
        .map(|nsis| nsis.display_language_selector && languages.len() > 1)
        .unwrap_or(false),
    ),
  );

  let custom_language_files = nsis.and_then(|nsis| nsis.custom_language_files.clone());

  let mut language_files_paths = Vec::new();
  for lang in &languages {
    // if user provided a custom lang file, we rewrite it with BOM
    if let Some(path) = custom_language_files.as_ref().and_then(|h| h.get(lang)) {
      let path = dunce::canonicalize(path)?;
      let path_with_bom = path
        .file_name()
        .map(|f| output_path.join(f))
        .unwrap_or_else(|| output_path.join(format!("{lang}_custom.nsh")));
      let content = std::fs::read(path)?;
      write_utf8_with_bom(&path_with_bom, content)?;
      language_files_paths.push(path_with_bom);
    } else {
      // if user has not provided a custom lang file,
      // we check our translated languages
      if let Some((file_name, content)) = get_lang_data(lang) {
        let path = output_path.join(file_name);
        write_utf8_with_bom(&path, content)?;
        language_files_paths.push(path);
      } else {
        log::warn!(
          "Custom tauri messages for {lang} are not translated.\nIf it is a valid language listed on <https://github.com/nsis-dev/nsis/tree/master/Contrib/Language%20files>, please open a Tauri feature request\n or you can provide a custom language file for it in `tauri.conf.json > bundle > windows > nsis > customLanguageFiles`"
        );
      }
    }
  }
  data.insert("language_files", to_json(language_files_paths));

  let main_binary = settings.main_binary()?;
  let main_binary_path = settings.binary_path(main_binary);
  data.insert("main_binary_name", to_json(main_binary.name()));
  data.insert("main_binary_path", to_json(&main_binary_path));

  let out_file = "nsis-output.exe";
  data.insert("out_file", to_json(out_file));

  let resources = generate_resource_data(settings)?;
  let resources_dirs =
    std::collections::HashSet::<PathBuf>::from_iter(resources.values().map(|r| r.0.to_owned()));

  let mut resources_ancestors = resources_dirs
    .iter()
    .flat_map(|p| p.ancestors())
    .collect::<Vec<_>>();
  resources_ancestors.sort_unstable();
  resources_ancestors.dedup();
  resources_ancestors.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
  resources_ancestors.pop(); // Last one is always ""

  // We need to convert / to \ for nsis to move the files into the correct dirs
  #[cfg(not(target_os = "windows"))]
  let resources: ResourcesMap = resources
    .into_iter()
    .map(|(r, p)| {
      (
        r,
        (
          p.0.display().to_string().replace('/', "\\").into(),
          p.1.display().to_string().replace('/', "\\").into(),
        ),
      )
    })
    .collect();
  #[cfg(not(target_os = "windows"))]
  let resources_ancestors: Vec<PathBuf> = resources_ancestors
    .into_iter()
    .map(|p| p.display().to_string().replace('/', "\\").into())
    .collect();
  #[cfg(not(target_os = "windows"))]
  let resources_dirs: Vec<PathBuf> = resources_dirs
    .into_iter()
    .map(|p| p.display().to_string().replace('/', "\\").into())
    .collect();

  data.insert("resources_ancestors", to_json(resources_ancestors));
  data.insert("resources_dirs", to_json(resources_dirs));
  data.insert("resources", to_json(&resources));

  let binaries = generate_binaries_data(settings)?;
  data.insert("binaries", to_json(&binaries));

  let estimated_size = generate_estimated_size(&main_binary_path, &binaries, &resources)?;
  data.insert("estimated_size", to_json(estimated_size));

  if let Some(file_associations) = settings.file_associations() {
    data.insert("file_associations", to_json(file_associations));
  }

  if let Some(protocols) = settings.deep_link_protocols() {
    let schemes = protocols
      .iter()
      .flat_map(|p| &p.schemes)
      .collect::<Vec<_>>();
    if !schemes.is_empty() {
      data.insert("deep_link_protocols", to_json(schemes));
    }
  }

  let silent_webview2_install = if let WebviewInstallMode::DownloadBootstrapper { silent }
  | WebviewInstallMode::EmbedBootstrapper { silent }
  | WebviewInstallMode::OfflineInstaller { silent } =
    settings.windows().webview_install_mode
  {
    silent
  } else {
    true
  };

  let webview2_install_mode = if updater {
    WebviewInstallMode::DownloadBootstrapper {
      silent: silent_webview2_install,
    }
  } else {
    settings.windows().webview_install_mode.clone()
  };

  let webview2_installer_args = to_json(if silent_webview2_install {
    "/silent"
  } else {
    ""
  });

  data.insert("webview2_installer_args", to_json(webview2_installer_args));
  data.insert(
    "install_webview2_mode",
    to_json(match webview2_install_mode {
      WebviewInstallMode::DownloadBootstrapper { silent: _ } => "downloadBootstrapper",
      WebviewInstallMode::EmbedBootstrapper { silent: _ } => "embedBootstrapper",
      WebviewInstallMode::OfflineInstaller { silent: _ } => "offlineInstaller",
      _ => "",
    }),
  );

  match webview2_install_mode {
    WebviewInstallMode::EmbedBootstrapper { silent: _ } => {
      let webview2_bootstrapper_path = download_webview2_bootstrapper(tauri_tools_path)?;
      data.insert(
        "webview2_bootstrapper_path",
        to_json(webview2_bootstrapper_path),
      );
    }
    WebviewInstallMode::OfflineInstaller { silent: _ } => {
      let webview2_installer_path =
        download_webview2_offline_installer(&tauri_tools_path.join(arch), arch)?;
      data.insert("webview2_installer_path", to_json(webview2_installer_path));
    }
    _ => {}
  }

  let mut handlebars = Handlebars::new();
  handlebars.register_helper("or", Box::new(handlebars_or));
  handlebars.register_helper("association-description", Box::new(association_description));
  handlebars.register_helper("no-escape", Box::new(handlebars_no_escape));
  handlebars.register_escape_fn(|s| {
    let mut output = String::new();
    for c in s.chars() {
      match c {
        '\"' => output.push_str("$\\\""),
        '$' => output.push_str("$$"),
        '`' => output.push_str("$\\`"),
        '\n' => output.push_str("$\\n"),
        '\t' => output.push_str("$\\t"),
        '\r' => output.push_str("$\\r"),
        _ => output.push(c),
      }
    }
    output
  });
  if let Some(path) = custom_template_path {
    handlebars
      .register_template_string("installer.nsi", std::fs::read_to_string(path)?)
      .map_err(|e| e.to_string())
      .expect("Failed to setup custom handlebar template");
  } else {
    handlebars
      .register_template_string("installer.nsi", include_str!("./installer.nsi"))
      .map_err(|e| e.to_string())
      .expect("Failed to setup handlebar template");
  }

  write_template_includes(&NSIS_TEMPLATE_INCLUDES, &output_path)?;

  let installer_nsi_path = output_path.join("installer.nsi");

  let package_base_name = format!(
    "{}_{}_{}-setup",
    settings.product_name(),
    settings.version_string(),
    arch,
  );

  let nsis_output_path = output_path.join(out_file);
  let nsis_installer_path = settings.project_out_directory().join(format!(
    "bundle/{}/{}.exe",
    if updater {
      NSIS_UPDATER_OUTPUT_FOLDER_NAME
    } else {
      NSIS_OUTPUT_FOLDER_NAME
    },
    package_base_name
  ));
  fs::create_dir_all(nsis_installer_path.parent().unwrap())?;

  if let Some(plugin_copy_path) = &plugins_to_sign_path {
    // makensis only embeds the plugins a script uses, including ones pulled in
    // by stock headers (MUI2, MultiUser) and installer hooks that the template
    // never names. To sign exactly those, compile the installer once without
    // compression or signing, find which plugins ended up in it, and sign them
    // before the real build.
    let mut probe_data = data.clone();
    // The probe installer is thrown away, so don't sign its uninstaller
    probe_data.remove("uninstaller_sign_cmd");
    write_utf8_with_bom(
      &installer_nsi_path,
      handlebars.render("installer.nsi", &probe_data)?,
    )?;

    log::info!(action = "Running"; "makensis to find the NSIS plugins the installer embeds");
    run_makensis(
      toolchain,
      settings,
      &installer_nsi_path,
      &output_path,
      &[
        // Overrides the script's own `SetCompressor`, which then warns
        "-X!pragma warning disable 8020",
        // Solid compression ignores `SetCompress`, so pick a non-solid
        // compressor and lock it in before turning compression off
        "-XSetCompressor /FINAL zlib",
        "-XSetCompress off",
      ],
    )?;

    let embedded_plugins =
      find_embedded_plugins(&plugin_copy_path.join(plugin_target), &nsis_output_path)?;
    fs::remove_file(&nsis_output_path)?;

    log::info!("Signing NSIS plugins");
    for path in embedded_plugins {
      try_sign(&path, settings)?;
    }
  }

  write_utf8_with_bom(
    &installer_nsi_path,
    handlebars.render("installer.nsi", &data)?,
  )?;

  log::info!(action = "Running"; "makensis to produce {}", display_path(&nsis_installer_path));
  run_makensis(toolchain, settings, &installer_nsi_path, &output_path, &[])?;

  fs::rename(nsis_output_path, &nsis_installer_path)?;

  if settings.windows().can_sign() {
    try_sign(&nsis_installer_path, settings)?;
  } else {
    #[cfg(not(target_os = "windows"))]
    log::warn!(
      "Signing, by default, is only supported on Windows hosts, but you can specify a custom signing command in `bundler > windows > sign_command`, for now, skipping signing the installer..."
    );
  }

  Ok(vec![nsis_installer_path])
}

fn run_makensis(
  toolchain: &NsisToolchain,
  settings: &Settings,
  installer_nsi_path: &Path,
  output_path: &Path,
  extra_args: &[&str],
) -> crate::Result<()> {
  let status = Command::new(&toolchain.compiler_path)
    .args(["-INPUTCHARSET", "UTF8", "-OUTPUTCHARSET", "UTF8"])
    .arg(match settings.log_level() {
      log::Level::Error => "-V1",
      log::Level::Warn => "-V2",
      log::Level::Info => "-V3",
      _ => "-V4",
    })
    // `-X` commands run in order before the script, so they must precede it
    .args(extra_args)
    .arg(installer_nsi_path)
    .current_dir(output_path)
    .piped()
    .map_err(|error| Error::CommandFailed {
      command: toolchain.compiler_path.display().to_string(),
      error,
    })?;
  if !status.success() {
    bail!("Failed to bundle app with makensis");
  }
  Ok(())
}

/// Returns the plugin DLLs in `plugins_dir` that are embedded in `installer`.
///
/// The installer must be compiled without compression, so that every embedded
/// plugin is stored verbatim and can be found byte for byte. This includes the
/// plugins of the uninstaller, which is itself stored inside the installer.
fn find_embedded_plugins(plugins_dir: &Path, installer: &Path) -> crate::Result<Vec<PathBuf>> {
  let mut plugins = Vec::new();
  for entry in fs::read_dir(plugins_dir).fs_context(
    "failed to read the NSIS plugins directory",
    plugins_dir.to_path_buf(),
  )? {
    let path = entry?.path();
    let is_dll = path
      .extension()
      .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"));
    if is_dll && path.is_file() {
      let contents = fs::read(&path)?;
      // An empty pattern would match anywhere
      if !contents.is_empty() {
        plugins.push((path, contents));
      }
    }
  }
  plugins.sort();

  // Search for all plugins in a single pass, streaming the installer since an
  // uncompressed one is as large as the app with all of its resources.
  //
  // The DLLs themselves come to about 200 KB, but left to choose, the crate
  // builds a DFA from that many pattern bytes, which takes over 200 MB. The
  // contiguous NFA takes about 2.5 MB and still scans at hundreds of MB/s.
  let searcher = AhoCorasick::builder()
    .kind(Some(AhoCorasickKind::ContiguousNFA))
    .build(plugins.iter().map(|(_, contents)| contents))
    .map_err(|error| Error::GenericError(format!("failed to search for NSIS plugins: {error}")))?;
  let installer_file = fs::File::open(installer).fs_context(
    "failed to open the NSIS probe installer",
    installer.to_path_buf(),
  )?;
  let mut embedded = vec![false; plugins.len()];
  for found in searcher.stream_find_iter(std::io::BufReader::new(installer_file)) {
    embedded[found?.pattern().as_usize()] = true;
  }

  Ok(
    plugins
      .into_iter()
      .zip(embedded)
      .filter_map(|((path, _), embedded)| embedded.then_some(path))
      .collect(),
  )
}

fn handlebars_or(
  h: &handlebars::Helper<'_>,
  _: &Handlebars<'_>,
  _: &handlebars::Context,
  _: &mut handlebars::RenderContext<'_, '_>,
  out: &mut dyn handlebars::Output,
) -> handlebars::HelperResult {
  let param1 = h.param(0).unwrap().render();
  let param2 = h.param(1).unwrap();

  out.write(&if param1.is_empty() {
    param2.render()
  } else {
    param1
  })?;
  Ok(())
}

fn association_description(
  h: &handlebars::Helper<'_>,
  _: &Handlebars<'_>,
  _: &handlebars::Context,
  _: &mut handlebars::RenderContext<'_, '_>,
  out: &mut dyn handlebars::Output,
) -> handlebars::HelperResult {
  let description = h.param(0).unwrap().render();
  let ext = h.param(1).unwrap();

  out.write(&if description.is_empty() {
    format!("{} File", ext.render().to_uppercase())
  } else {
    description
  })?;
  Ok(())
}

fn handlebars_no_escape(
  h: &handlebars::Helper<'_>,
  _: &Handlebars<'_>,
  _: &handlebars::Context,
  _: &mut handlebars::RenderContext<'_, '_>,
  out: &mut dyn handlebars::Output,
) -> handlebars::HelperResult {
  // get parameter from helper or throw an error
  let param = h
    .param(0)
    .ok_or(handlebars::RenderErrorReason::ParamNotFoundForIndex(
      "no-escape",
      0,
    ))?;
  write!(out, "{}", param.render())?;
  Ok(())
}

/// BTreeMap<OriginalPath, (ParentOfTargetPath, TargetPath)>
type ResourcesMap = BTreeMap<PathBuf, (PathBuf, PathBuf)>;
fn generate_resource_data(settings: &Settings) -> crate::Result<ResourcesMap> {
  let mut resources = ResourcesMap::new();

  let cwd = std::env::current_dir()?;

  let mut added_resources = Vec::new();

  // Adding WebViewer2Loader.dll in case windows-gnu toolchain is used
  if settings.target().ends_with("-gnu") {
    let loader_path =
      dunce::simplified(&settings.project_out_directory().join("WebView2Loader.dll")).to_path_buf();
    if loader_path.exists() {
      if settings.windows().can_sign() {
        try_sign(&loader_path, settings)?;
      }
      added_resources.push(loader_path.clone());
      resources.insert(
        loader_path,
        (PathBuf::new(), PathBuf::from("WebView2Loader.dll")),
      );
    }
  }

  if settings.windows().bundle_vc_runtime {
    for dll in vc_runtime_dlls(settings.binary_arch())? {
      let dll = dunce::simplified(&dll).to_path_buf();
      if added_resources.contains(&dll) {
        continue;
      }
      let target = PathBuf::from(
        dll
          .file_name()
          .expect("failed to extract Visual C++ runtime DLL filename"),
      );
      added_resources.push(dll.clone());
      resources.insert(dll, (PathBuf::new(), target));
    }
  }

  for resource in settings.resource_files().iter() {
    let resource = resource?;

    let src = cwd.join(resource.path());
    let resource_path = dunce::simplified(&src).to_path_buf();

    // In some glob resource paths like `assets/**/*` a file might appear twice
    // because the `tauri_utils::resources::ResourcePaths` iterator also reads a directory
    // when it finds one. So we must check it before processing the file.
    if added_resources.contains(&resource_path) {
      continue;
    }
    added_resources.push(resource_path.clone());

    if settings.windows().can_sign() && should_sign(&resource_path)? {
      try_sign(&resource_path, settings)?;
    }

    let target_path = resource.target();
    resources.insert(
      resource_path,
      (
        target_path
          .parent()
          .expect("Couldn't get parent of target path")
          .to_path_buf(),
        target_path.to_path_buf(),
      ),
    );
  }

  Ok(resources)
}

/// BTreeMap<OriginalPath, TargetFileName>
type BinariesMap = BTreeMap<PathBuf, String>;
fn generate_binaries_data(settings: &Settings) -> crate::Result<BinariesMap> {
  let mut binaries = BinariesMap::new();
  let cwd = std::env::current_dir()?;

  for src in settings.external_binaries() {
    let src = src?;
    let binary_path = dunce::canonicalize(cwd.join(&src))?;
    let dest_filename = src
      .file_name()
      .expect("failed to extract external binary filename")
      .to_string_lossy()
      .replace(&format!("-{}", settings.target()), "");
    binaries.insert(binary_path, dest_filename);
  }

  for bin in settings.binaries() {
    if !bin.main() {
      let bin_path = settings.binary_path(bin);
      binaries.insert(
        bin_path.clone(),
        bin_path
          .file_name()
          .expect("failed to extract external binary filename")
          .to_string_lossy()
          .to_string(),
      );
    }
  }

  Ok(binaries)
}

fn generate_estimated_size(
  main: &PathBuf,
  binaries: &BinariesMap,
  resources: &ResourcesMap,
) -> crate::Result<u64> {
  let mut size = 0;
  for k in std::iter::once(main)
    .chain(binaries.keys())
    .chain(resources.keys())
  {
    size += std::fs::metadata(k)
      .map_err(|error| Error::Fs {
        context: "when getting size of",
        path: k.to_path_buf(),
        error,
      })?
      .len();
  }
  Ok(size / 1024)
}

/// The name NSIS knows a language by, which is not always the name of the
/// language in English.
///
/// `MUI_LANGUAGE` loads `Contrib/Language files/<name>.nlf` from the toolset and
/// defines `LANG_<NAME>` from it, so a name the toolset does not ship is a
/// language table that never loads and a `LANG_<NAME>` nothing defines.
fn nsis_language_name(language: &str) -> &str {
  // NSIS ships this language as `Farsi`, which is what its `Farsi.nsh` declares
  // with `!insertmacro LANGFILE "Farsi" "Persian" ...`: `Farsi` is the
  // identifier and `Persian` only the English name. The bundler accepted
  // `Persian` before it shipped the translation under the right name, so it is
  // kept as a deprecated alias rather than silently breaking those configs.
  // TODO(v3): remove the `persian` alias
  if language.eq_ignore_ascii_case("persian") {
    log::warn!(
      "`{language}` is not a language NSIS knows, it calls this language `Farsi`. Rename it to `Farsi` in `bundle > windows > nsis > languages`, the old name will stop working in the next major version."
    );
    "Farsi"
  } else {
    language
  }
}

fn get_lang_data(lang: &str) -> Option<(String, &[u8])> {
  let path = format!("{lang}.nsh");
  let content: &[u8] = match lang.to_lowercase().as_str() {
    "arabic" => include_bytes!("./languages/Arabic.nsh"),
    "bulgarian" => include_bytes!("./languages/Bulgarian.nsh"),
    "dutch" => include_bytes!("./languages/Dutch.nsh"),
    "english" => include_bytes!("./languages/English.nsh"),
    "german" => include_bytes!("./languages/German.nsh"),
    "hebrew" => include_bytes!("./languages/Hebrew.nsh"),
    "italian" => include_bytes!("./languages/Italian.nsh"),
    "japanese" => include_bytes!("./languages/Japanese.nsh"),
    "korean" => include_bytes!("./languages/Korean.nsh"),
    "portuguesebr" => include_bytes!("./languages/PortugueseBR.nsh"),
    "russian" => include_bytes!("./languages/Russian.nsh"),
    "tradchinese" => include_bytes!("./languages/TradChinese.nsh"),
    "simpchinese" => include_bytes!("./languages/SimpChinese.nsh"),
    "french" => include_bytes!("./languages/French.nsh"),
    "spanish" => include_bytes!("./languages/Spanish.nsh"),
    "spanishinternational" => include_bytes!("./languages/SpanishInternational.nsh"),
    // `persian` is kept as a deprecated alias so existing configurations keep
    // building, see `nsis_language_name`
    // TODO(v3): remove the `persian` alias
    "farsi" | "persian" => include_bytes!("./languages/Farsi.nsh"),
    "turkish" => include_bytes!("./languages/Turkish.nsh"),
    "swedish" => include_bytes!("./languages/Swedish.nsh"),
    "polish" => include_bytes!("./languages/Polish.nsh"),
    "portuguese" => include_bytes!("./languages/Portuguese.nsh"),
    "ukrainian" => include_bytes!("./languages/Ukrainian.nsh"),
    "norwegian" => include_bytes!("./languages/Norwegian.nsh"),
    "vietnamese" => include_bytes!("./languages/Vietnamese.nsh"),
    _ => return None,
  };
  Some((path, content))
}

/// Recursively writes the contents of `dir` into `output_path`.
fn write_template_includes(dir: &include_dir::Dir<'_>, output_path: &Path) -> crate::Result<()> {
  for file in dir.files() {
    let path = output_path.join(file.path());
    if let Some(parent) = path.parent() {
      fs::create_dir_all(parent)?;
    }
    write_utf8_with_bom(path, file.contents())?;
  }

  for dir in dir.dirs() {
    write_template_includes(dir, output_path)?;
  }

  Ok(())
}

fn write_utf8_with_bom<P: AsRef<Path>, C: AsRef<[u8]>>(path: P, content: C) -> crate::Result<()> {
  use std::fs::File;
  use std::io::{BufWriter, Write};

  let file = File::create(path)?;
  let mut output = BufWriter::new(file);
  output.write_all(&[0xEF, 0xBB, 0xBF])?; // UTF-8 BOM
  output.write_all(content.as_ref())?;
  Ok(())
}

/// Compiles the NSIS template with makensis, which is the only thing that knows
/// NSIS's own rules.
///
/// `installer.nsi` and every file it includes share one flat, case-insensitive
/// namespace, so makensis aborts with `variable "x" already declared` when two
/// of them declare the same name and with `name "x" in use by constant` when
/// one of them takes a name NSIS already uses. Reading a variable that was
/// never declared is only a warning, which the template here turns into an
/// error as well.
///
/// Declarations behind `!if` and language files only reach the compiler when a
/// configuration pulls them in, so one build cannot see all of them. The
/// configurations below are picked to take every branch of the template at
/// least once.
///
/// Windows only: everywhere else makensis has to be installed by hand, while
/// here the bundler downloads and caches the toolset itself on first run, the
/// same way it does when bundling an app.
#[cfg(all(test, target_os = "windows"))]
mod tests {
  use super::*;
  use crate::bundle::{
    settings::{
      BundleBinary, BundleSettings, CustomSignCommandSettings, NsisSettings, PackageSettings,
      SettingsBuilder, WindowsSettings,
    },
    windows::util::{WEBVIEW2_OFFLINE_INSTALLER_X64_URL, webview2_guid_path},
  };
  use std::collections::HashMap;
  use tauri_utils::config::{AssociationExt, DeepLinkProtocol, FileAssociation};

  /// A template configuration to compile.
  struct Configuration {
    name: &'static str,
    target: &'static str,
    install_mode: NSISInstallerMode,
    webview_install_mode: WebviewInstallMode,
    minimum_webview2_version: Option<&'static str>,
    allow_downgrades: bool,
    compression: NsisCompression,
    /// Every built-in language rather than just English, which is the only way
    /// the compiler reads the other language files at all.
    all_languages: bool,
    display_language_selector: bool,
    /// A hook file defining all four `NSIS_HOOK_*` macros, for the
    /// `!ifmacrodef` branches. The uninstall hook calls a stock plugin nothing
    /// else uses, so that the uninstaller embeds a plugin only a hook names.
    installer_hooks: bool,
    optional_content: OptionalContent,
    images: Images,
    /// A custom signing command, which the bundler runs over the NSIS plugins
    /// in a copy of its own for the template to add with `!addplugindir`, and
    /// hands to the template for makensis to run over the uninstaller.
    sign: bool,
  }

  /// Which of the five icon and image settings a configuration sets. The
  /// uninstaller header image stands on its own because the template has an arm
  /// for it being the only one set.
  enum Images {
    None,
    AllButUninstallerHeader,
    OnlyUninstallerHeader,
  }

  /// Whether a configuration sets a homepage, a license, a start menu folder, a
  /// file association, a deep link protocol, a second binary and a resource.
  ///
  /// Where the resource lands matters on its own: the uninstaller removes the
  /// directories of a resource that is in one, and the template drops the last
  /// of those directories, which is the only one a resource at the root of the
  /// install directory has.
  enum OptionalContent {
    None,
    RootResource,
    NestedResource,
  }

  /// Takes every branch of the template, bar the `!ifdef SHCNE_ASSOCCHANGED`
  /// and `!ifdef SHCNF_FLUSH` guards of `includes/FileAssociation.nsh`, which
  /// only take their branch if something defined those names first, and nothing
  /// the bundler ships does.
  ///
  /// The install mode and the architecture are picked together, because the
  /// default install directory and the MultiUser setup both branch on the
  /// architecture inside a branch on the install mode, so a pair only compiles
  /// the arms of the one configuration that has it.
  fn configurations() -> Vec<Configuration> {
    vec![
      // Nothing optional configured, which is also the only configuration where
      // the WebView2 section is skipped entirely
      Configuration {
        name: "minimal",
        target: "i686-pc-windows-msvc",
        install_mode: NSISInstallerMode::CurrentUser,
        webview_install_mode: WebviewInstallMode::Skip,
        minimum_webview2_version: None,
        allow_downgrades: true,
        compression: NsisCompression::None,
        all_languages: false,
        display_language_selector: false,
        installer_hooks: false,
        optional_content: OptionalContent::None,
        images: Images::None,
        sign: false,
      },
      // Everything optional configured at once, bar the uninstaller header
      // image, which the `current-user` configuration takes on its own
      Configuration {
        name: "full",
        target: "x86_64-pc-windows-msvc",
        install_mode: NSISInstallerMode::Both,
        webview_install_mode: WebviewInstallMode::DownloadBootstrapper { silent: true },
        minimum_webview2_version: Some("110.0.1531.0"),
        allow_downgrades: false,
        compression: NsisCompression::Lzma,
        all_languages: true,
        display_language_selector: true,
        installer_hooks: true,
        optional_content: OptionalContent::RootResource,
        images: Images::AllButUninstallerHeader,
        sign: true,
      },
      // `perMachine` with the WebView2 section present but no minimum version,
      // which is the pair the two configurations above never compile together,
      // and the resource in a directory of its own
      Configuration {
        name: "per-machine",
        target: "aarch64-pc-windows-msvc",
        install_mode: NSISInstallerMode::PerMachine,
        webview_install_mode: WebviewInstallMode::DownloadBootstrapper { silent: false },
        minimum_webview2_version: None,
        allow_downgrades: false,
        compression: NsisCompression::Bzip2,
        all_languages: true,
        display_language_selector: false,
        installer_hooks: false,
        optional_content: OptionalContent::NestedResource,
        images: Images::None,
        sign: false,
      },
      // `currentUser` with a minimum version but no hooks, for the remaining
      // install mode and minimum version pair, the `embedBootstrapper` arm and
      // the uninstaller header image on its own
      Configuration {
        name: "current-user",
        target: "x86_64-pc-windows-msvc",
        install_mode: NSISInstallerMode::CurrentUser,
        webview_install_mode: WebviewInstallMode::EmbedBootstrapper { silent: true },
        minimum_webview2_version: Some("110.0.1531.0"),
        allow_downgrades: true,
        compression: NsisCompression::Zlib,
        all_languages: false,
        display_language_selector: false,
        installer_hooks: true,
        optional_content: OptionalContent::None,
        images: Images::OnlyUninstallerHeader,
        sign: false,
      },
      // The three install mode and architecture pairs the configurations above
      // leave out. Nothing optional is configured, so each one only compiles
      // the handful of lines its pair is there for, bar `per-machine-x64`,
      // which carries the `offlineInstaller` arm as well
      Configuration {
        name: "both-arm64",
        target: "aarch64-pc-windows-msvc",
        install_mode: NSISInstallerMode::Both,
        webview_install_mode: WebviewInstallMode::Skip,
        minimum_webview2_version: None,
        allow_downgrades: true,
        compression: NsisCompression::None,
        all_languages: false,
        display_language_selector: false,
        installer_hooks: false,
        optional_content: OptionalContent::None,
        images: Images::None,
        sign: false,
      },
      Configuration {
        name: "per-machine-x64",
        target: "x86_64-pc-windows-msvc",
        install_mode: NSISInstallerMode::PerMachine,
        webview_install_mode: WebviewInstallMode::OfflineInstaller { silent: true },
        minimum_webview2_version: None,
        allow_downgrades: true,
        compression: NsisCompression::None,
        all_languages: false,
        display_language_selector: false,
        installer_hooks: false,
        optional_content: OptionalContent::None,
        images: Images::None,
        sign: false,
      },
      Configuration {
        name: "per-machine-x86",
        target: "i686-pc-windows-msvc",
        install_mode: NSISInstallerMode::PerMachine,
        webview_install_mode: WebviewInstallMode::Skip,
        minimum_webview2_version: None,
        allow_downgrades: true,
        compression: NsisCompression::None,
        all_languages: false,
        display_language_selector: false,
        installer_hooks: false,
        optional_content: OptionalContent::None,
        images: Images::None,
        sign: false,
      },
    ]
  }

  /// Writes the template the bundler ships with the `!pragma`s that turn a
  /// reference to a variable that was never declared (warning 6000) and a
  /// variable nothing reads or writes (warning 6001) into errors, and returns it
  /// as a custom template. NSIS prints the name instead of a value for the first
  /// one, so without this the installer ships a broken string.
  fn template_with_fatal_warnings(dir: &Path) -> PathBuf {
    let path = dir.join("template.nsi");
    fs::write(
      &path,
      format!(
        "!pragma warning error 6000\n!pragma warning error 6001\n{}",
        include_str!("./installer.nsi")
      ),
    )
    .unwrap();
    path
  }

  /// Every language the bundler ships a file for, so that the compiler reads all
  /// of them rather than only the ones a default build configures.
  fn all_languages() -> Vec<String> {
    [
      "Arabic",
      "Bulgarian",
      "Dutch",
      "English",
      "Farsi",
      "French",
      "German",
      "Hebrew",
      "Italian",
      "Japanese",
      "Korean",
      "Norwegian",
      "Portuguese",
      "PortugueseBR",
      "Russian",
      "SimpChinese",
      "Spanish",
      "SpanishInternational",
      "Swedish",
      "TradChinese",
      "Turkish",
      "Ukrainian",
      "Vietnamese",
    ]
    .iter()
    .map(|language| language.to_string())
    .collect()
  }

  /// A one pixel, 32 bit icon: an icon directory with a single entry, a bitmap
  /// header, one opaque pixel and an empty mask. `MUI_ICON` becomes NSIS's
  /// `Icon` command, which reads the file and rejects anything that is not an
  /// icon.
  const ICON: &[u8] = &[
    0, 0, 1, 0, 1, 0, 1, 1, 0, 0, 1, 0, 32, 0, 48, 0, 0, 0, 22, 0, 0, 0, 40, 0, 0, 0, 1, 0, 0, 0,
    2, 0, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0,
  ];

  /// A one pixel, 24 bit bitmap. The images only have to exist, since NSIS packs
  /// them into the installer without reading them.
  const BITMAP: &[u8] = &[
    0x42, 0x4D, 58, 0, 0, 0, 0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0,
    24, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
  ];

  /// Puts a stand-in for the WebView2 offline installer where the bundler looks
  /// for the copy it downloads, and returns the tools directory to hand it.
  ///
  /// The real installer is 130 MB of runtime that makensis packs into the output
  /// without reading, and the stand-in goes in a tools directory of this
  /// configuration's own rather than the shared cache, so that no later build
  /// can ship it. That costs this configuration its own copy of the NSIS
  /// toolset. Only the name of the file comes from the network, which is one
  /// redirect away.
  fn fake_webview2_offline_installer(dir: &Path) -> crate::Result<PathBuf> {
    let tools = dir.join("tools");
    let (guid, filename) = webview2_guid_path(WEBVIEW2_OFFLINE_INSTALLER_X64_URL)?;
    // `.tauri` and the architecture are what the bundler joins onto the
    // directory it is given
    let path = tools.join(".tauri").join("x64").join(guid);
    fs::create_dir_all(&path)?;
    fs::write(path.join(filename), b"webview2 offline installer")?;
    Ok(tools)
  }

  /// Compiles the installer of `configuration` and returns it along with the
  /// temporary directory holding it and the rest of the build.
  ///
  /// With a certificate thumbprint, the bundler signs with the certificate in
  /// place of the custom command a configuration that signs otherwise runs.
  fn compile(
    configuration: &Configuration,
    certificate_thumbprint: Option<&str>,
  ) -> crate::Result<(tempfile::TempDir, PathBuf)> {
    let sign = configuration.sign || certificate_thumbprint.is_some();
    // The name goes in the directory makensis prints as it compiles, which is
    // the only thing tying its output to a configuration
    let dir = tempfile::Builder::new()
      .prefix(&format!("nsis-{}-", configuration.name))
      .tempdir()
      .unwrap();
    let out = dir.path().join("out");
    fs::create_dir_all(&out).unwrap();

    // makensis only needs the files to exist, not to be real executables
    fs::write(out.join("app.exe"), b"main binary").unwrap();

    let mut binaries = vec![BundleBinary::new("app".into(), true)];
    let mut bundle_settings = BundleSettings {
      identifier: Some("com.tauri.nsis-template-test".into()),
      publisher: Some("Tauri".into()),
      copyright: Some("Tauri".into()),
      ..Default::default()
    };

    let optional_content = !matches!(configuration.optional_content, OptionalContent::None);
    if optional_content {
      fs::write(out.join("helper.exe"), b"second binary").unwrap();
      binaries.push(BundleBinary::new("helper".into(), false));

      let license = dir.path().join("LICENSE.txt");
      fs::write(&license, b"license").unwrap();

      bundle_settings.homepage = Some("https://tauri.app".into());
      bundle_settings.license_file = Some(license);
      // The resource is the manifest rather than a file in `dir` because
      // resources are globbed from the working directory, which cargo sets to
      // the crate root, and an absolute path loses its drive letter on the way
      // through `resources::normalize`, leaving it on whichever drive that
      // directory happens to be
      match configuration.optional_content {
        OptionalContent::None => {}
        OptionalContent::RootResource => {
          bundle_settings.resources = Some(vec!["Cargo.toml".into()])
        }
        // The map form rather than the list, because the list derives the
        // target from the source and the source has to stay a relative path.
        // Setting both of them is a panic
        OptionalContent::NestedResource => {
          bundle_settings.resources_map = Some(HashMap::from([(
            "Cargo.toml".to_string(),
            "resources/nested/Cargo.toml".to_string(),
          )]))
        }
      }
      bundle_settings.file_associations = Some(vec![FileAssociation {
        ext: vec![AssociationExt("myext".into())],
        content_types: None,
        name: Some("MyExt".into()),
        description: Some(r#"Quarterly `draft` "$5" report"#.into()),
        role: Default::default(),
        mime_type: None,
        rank: Default::default(),
        exported_type: None,
        android_intent_action_filters: None,
      }]);
      bundle_settings.deep_link_protocols = Some(vec![DeepLinkProtocol {
        schemes: vec!["mydeeplink".into()],
        domains: Vec::new(),
        name: Some("My deep link".into()),
        role: Default::default(),
      }]);
    }

    let installer_hooks = configuration.installer_hooks.then(|| {
      let path = dir.path().join("hooks.nsh");
      fs::write(
        &path,
        "!macro NSIS_HOOK_PREINSTALL\n!macroend\n\
         !macro NSIS_HOOK_POSTINSTALL\n!macroend\n\
         !macro NSIS_HOOK_PREUNINSTALL\n  nsExec::Exec '\"$SYSDIR\\cmd.exe\" /c exit 0'\n!macroend\n\
         !macro NSIS_HOOK_POSTUNINSTALL\n!macroend\n",
      )
      .unwrap();
      path
    });

    let image = |name: &str, bytes: &[u8]| {
      let path = dir.path().join(name);
      fs::write(&path, bytes).unwrap();
      path
    };
    let all_but_uninstaller_header =
      matches!(configuration.images, Images::AllButUninstallerHeader);

    bundle_settings.windows = WindowsSettings {
      webview_install_mode: configuration.webview_install_mode.clone(),
      allow_downgrades: configuration.allow_downgrades,
      minimum_webview2_version: configuration
        .minimum_webview2_version
        .map(|version| version.to_string()),
      // A command that does nothing but succeed, because what the template
      // needs is for the bundler to have made the copy of the plugins that
      // signing them calls for and to have put the command itself in
      // `!uninstfinalize`, which makensis runs as it compiles
      certificate_thumbprint: certificate_thumbprint.map(str::to_string),
      sign_command: (configuration.sign && certificate_thumbprint.is_none()).then(|| {
        CustomSignCommandSettings {
          cmd: "cmd".into(),
          args: vec!["/c".into(), "exit".into(), "0".into()],
        }
      }),
      nsis: Some(NsisSettings {
        template: Some(template_with_fatal_warnings(dir.path())),
        install_mode: configuration.install_mode,
        compression: configuration.compression,
        display_language_selector: configuration.display_language_selector,
        languages: configuration.all_languages.then(all_languages),
        start_menu_folder: optional_content.then(|| "Tauri Tests".to_string()),
        installer_hooks,
        installer_icon: all_but_uninstaller_header.then(|| image("icon.ico", ICON)),
        header_image: all_but_uninstaller_header.then(|| image("header.bmp", BITMAP)),
        sidebar_image: all_but_uninstaller_header.then(|| image("sidebar.bmp", BITMAP)),
        uninstaller_icon: all_but_uninstaller_header.then(|| image("uninstaller.ico", ICON)),
        uninstaller_header_image: matches!(configuration.images, Images::OnlyUninstallerHeader)
          .then(|| image("uninstaller-header.bmp", BITMAP)),
        ..Default::default()
      }),
      ..Default::default()
    };

    let mut builder = SettingsBuilder::new()
      .project_out_directory(&out)
      .package_settings(PackageSettings {
        // The apostrophe is allowed by the config schema and the template has
        // to keep it out of the single quoted strings it hands to `System::Call`
        product_name: "Tauri's NSIS Template Test".into(),
        version: "1.0.0".into(),
        description: "NSIS template test".into(),
        homepage: bundle_settings.homepage.clone(),
        authors: None,
        default_run: None,
      })
      .binaries(binaries)
      .target(configuration.target.into())
      .bundle_settings(bundle_settings)
      // makensis warnings only reach the log at this level
      .log_level(log::Level::Debug)
      // Signing is skipped where there is no command to run, and has to go
      // ahead where there is one: the bundler leaves the uninstaller signing
      // command out of the template data when it is told not to sign
      .no_sign(!sign)
      .binary_patching(false);

    if matches!(
      configuration.webview_install_mode,
      WebviewInstallMode::OfflineInstaller { .. }
    ) {
      builder = builder.local_tools_directory(fake_webview2_offline_installer(dir.path())?);
    }

    let settings = builder.build().unwrap();

    let installer = bundle_project(&settings, false)?.remove(0);

    Ok((dir, installer))
  }

  // Serial because the mirror tests of `http_utils` set the environment
  // variable that redirects the toolset download, and environment variables
  // belong to the whole process
  #[test]
  #[serial_test::serial]
  fn template_compiles_in_every_configuration() {
    let configurations = configurations();

    // Every configuration is compiled even after one has failed, so that the
    // failure names all of the broken ones rather than only the first
    let failures = configurations
      .iter()
      .filter_map(|configuration| {
        compile(configuration, None)
          .err()
          .map(|error| format!("  `{}`: {error}", configuration.name))
      })
      .collect::<Vec<_>>();

    assert!(
      failures.is_empty(),
      // The makensis output says why, and names the temporary directory of the
      // configuration it belongs to
      "the NSIS template does not compile in {} of {} configurations:\n{}",
      failures.len(),
      configurations.len(),
      failures.join("\n")
    );
  }

  /// Extracts `archive` into `destination` with 7-Zip, which reads NSIS
  /// installers and rebuilds the uninstaller the way `WriteUninstaller` does.
  fn extract_with_7zip(archive: &Path, destination: &Path) {
    let seven_zip = std::env::var_os("TAURI_BUNDLER_TEST_7ZIP")
      .map(PathBuf::from)
      .unwrap_or_else(|| PathBuf::from("7z"));
    let status = Command::new(&seven_zip)
      .arg("x")
      .arg("-y")
      .arg(format!("-o{}", destination.display()))
      .arg(archive)
      .stdout(std::process::Stdio::null())
      .status()
      .unwrap_or_else(|error| panic!("failed to run {}: {error}", seven_zip.display()));
    assert!(
      status.success(),
      "7-Zip failed to extract {}",
      archive.display()
    );
  }

  /// The Authenticode signature of a file, as Windows reports it.
  #[derive(Debug)]
  struct Signature {
    /// `Valid`, `NotSigned`, `UnknownError` (untrusted root), `HashMismatch`...
    status: String,
    /// The SHA-1 thumbprint of the signer certificate, empty when unsigned.
    signer_thumbprint: String,
  }

  /// Reads the Authenticode signatures of `paths` in one PowerShell call.
  ///
  /// Unlike `signtool verify /pa`, this says which certificate signed a file,
  /// so a file that arrived signed by someone else does not pass for one the
  /// bundler signed.
  fn signatures(paths: &[PathBuf]) -> Vec<Signature> {
    let quoted = paths
      .iter()
      .map(|path| format!("'{}'", path.display().to_string().replace('\'', "''")))
      .collect::<Vec<_>>()
      .join(",");
    // On stdin rather than in `-Command`, so that no quoting is lost on the
    // way through the command line. Single quotes only, and `-LiteralPath`, so
    // that `$PLUGINSDIR` in the paths stays as it is
    let script = format!(
      "@({quoted}) | ForEach-Object {{ \
         $s = Get-AuthenticodeSignature -LiteralPath $_; \
         [string]$s.Status + '|' + [string]$s.SignerCertificate.Thumbprint }}\n"
    );
    let mut child = Command::new("powershell")
      .args(["-NoProfile", "-NonInteractive", "-Command", "-"])
      .stdin(std::process::Stdio::piped())
      .stdout(std::process::Stdio::piped())
      .stderr(std::process::Stdio::piped())
      .spawn()
      .expect("failed to run PowerShell");
    {
      use std::io::Write;
      let mut stdin = child.stdin.take().unwrap();
      stdin.write_all(script.as_bytes()).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
      output.status.success(),
      "Get-AuthenticodeSignature failed: {}",
      String::from_utf8_lossy(&output.stderr)
    );
    let signatures = String::from_utf8_lossy(&output.stdout)
      .lines()
      .map(|line| {
        let (status, thumbprint) = line.trim().split_once('|').unwrap();
        Signature {
          status: status.to_string(),
          signer_thumbprint: thumbprint.to_string(),
        }
      })
      .collect::<Vec<_>>();
    assert_eq!(signatures.len(), paths.len(), "missing signatures");
    signatures
  }

  /// The names of the plugins embedded in an extracted installer, leaving out
  /// the other files NSIS extracts next to them, such as the MUI images.
  fn plugin_names(extracted: &Path) -> Vec<String> {
    let mut names = fs::read_dir(extracted.join("$PLUGINSDIR"))
      .unwrap()
      .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
      .filter(|name| name.to_ascii_lowercase().ends_with(".dll"))
      .collect::<Vec<_>>();
    names.sort();
    names
  }

  /// Signs the `full` configuration with a real certificate and checks that
  /// everything signable the installer ships is signed: the installer itself,
  /// its uninstaller, and the plugins embedded in either of them. Also checks
  /// that the plugins nothing embeds are left alone.
  ///
  /// Needs the thumbprint of a code signing certificate in the current user's
  /// store that chains to a trusted root, and 7-Zip, which CI sets up. Each
  /// signature is checked against that thumbprint, not only for being valid.
  #[test]
  #[serial_test::serial]
  fn signed_installer_contains_only_signed_binaries() {
    let Some(thumbprint) = std::env::var("TAURI_BUNDLER_TEST_CERTIFICATE_THUMBPRINT").ok() else {
      // CI must not skip this silently
      assert!(
        std::env::var_os("CI").is_none(),
        "TAURI_BUNDLER_TEST_CERTIFICATE_THUMBPRINT is not set"
      );
      eprintln!("skipping: TAURI_BUNDLER_TEST_CERTIFICATE_THUMBPRINT is not set");
      return;
    };

    let configuration = configurations()
      .into_iter()
      .find(|configuration| configuration.name == "full")
      .unwrap();
    let (dir, installer) = compile(&configuration, Some(&thumbprint)).unwrap();

    let extracted_installer = dir.path().join("extracted-installer");
    extract_with_7zip(&installer, &extracted_installer);
    let uninstaller = extracted_installer.join("uninstall.exe");
    let extracted_uninstaller = dir.path().join("extracted-uninstaller");
    extract_with_7zip(&uninstaller, &extracted_uninstaller);

    // `UserInfo` comes from `MultiUser.nsh` for `installMode: both`, `LangDLL`
    // from the language selector, and `nsExec` only from the uninstall hook,
    // so the uninstaller is the only one that embeds it
    assert_eq!(
      plugin_names(&extracted_installer),
      [
        "LangDLL.dll",
        "NSISdl.dll",
        "StartMenu.dll",
        "System.dll",
        "UserInfo.dll",
        "nsDialogs.dll",
        "nsis_tauri_utils.dll",
      ]
    );
    assert!(
      plugin_names(&extracted_uninstaller)
        .iter()
        .any(|name| name == "nsExec.dll"),
      "the uninstaller does not embed the plugin its hook calls"
    );

    let mut shipped = vec![installer, uninstaller];
    for extracted in [&extracted_installer, &extracted_uninstaller] {
      for name in plugin_names(extracted) {
        shipped.push(extracted.join("$PLUGINSDIR").join(name));
      }
    }
    // Every one of them must carry a valid signature by the test certificate
    // in particular, not just any trusted one
    let not_ours = shipped
      .iter()
      .zip(signatures(&shipped))
      .filter(|(_, signature)| {
        signature.status != "Valid"
          || !signature
            .signer_thumbprint
            .eq_ignore_ascii_case(&thumbprint)
      })
      .collect::<Vec<_>>();
    assert!(
      not_ours.is_empty(),
      "the installer ships binaries not signed with the test certificate {thumbprint}: {not_ours:#?}"
    );

    // The bundler signs its own copy of the plugins, next to the installer
    // script. Plugins the installer never embeds must stay unsigned there
    let plugin_copy = dir
      .path()
      .join("out")
      .join("nsis")
      .join("x64")
      .join("Plugins")
      .join("x86-unicode");
    let unused = ["Dialer.dll", "TypeLib.dll"].map(|name| plugin_copy.join(name));
    for (path, signature) in unused.iter().zip(signatures(&unused)) {
      assert!(path.exists(), "{} is missing", path.display());
      assert_eq!(
        signature.status,
        "NotSigned",
        "the bundler signed {}, which the installer does not embed",
        path.display()
      );
    }
  }
}
