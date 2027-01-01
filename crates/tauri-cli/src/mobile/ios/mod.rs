// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use cargo_mobile2::{
  apple::{
    config::{
      Config as AppleConfig, Metadata as AppleMetadata, Platform as ApplePlatform,
      Raw as RawAppleConfig,
    },
    device::{self, Device},
    target::Target,
    teams::find_development_teams,
  },
  config::app::{App, DEFAULT_ASSET_DIR},
  env::Env,
  opts::NoiseLevel,
  os,
  util::{prompt, relativize_path},
};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use sublime_fuzzy::best_match;
use tauri_utils::resources::ResourcePaths;

use super::{
  CliOptions, MIN_DEVICE_MATCH_SCORE, OptionsHandle, Target as MobileTarget, ensure_init, env,
  get_app, init::command as init_command, log_finished, read_options,
};
use crate::{
  ConfigValue, Error, Result,
  error::{Context, ErrorExt},
  helpers::{
    config::{BundleResources, Config as TauriConfig, ConfigMetadata},
    pbxproj, strip_semver_prerelease_tag,
  },
};

use std::{
  env::{set_var, var_os},
  fs::create_dir_all,
  path::Path,
  str::FromStr,
  thread::sleep,
  time::Duration,
};

mod build;
mod dev;
pub(crate) mod project;
mod run;
mod xcode_script;

pub const APPLE_DEVELOPMENT_TEAM_ENV_VAR_NAME: &str = "APPLE_DEVELOPMENT_TEAM";
pub const LIB_OUTPUT_FILE_NAME: &str = "libapp.a";

#[derive(Parser)]
#[clap(
  author,
  version,
  about = "iOS commands",
  subcommand_required(true),
  arg_required_else_help(true)
)]
pub struct Cli {
  #[clap(subcommand)]
  command: Commands,
}

#[derive(Debug, Parser)]
#[clap(about = "Initialize iOS target in the project")]
pub struct InitOptions {
  /// Skip prompting for values
  #[clap(long, env = "CI")]
  ci: bool,
  /// Reinstall dependencies
  #[clap(short, long)]
  reinstall_deps: bool,
  /// Skips installing rust toolchains via rustup
  #[clap(long)]
  skip_targets_install: bool,
  /// JSON strings or paths to JSON, JSON5 or TOML files to merge with the default configuration file
  ///
  /// Configurations are merged in the order they are provided, which means a particular value overwrites previous values when a config key-value pair conflicts.
  ///
  /// Note that a platform-specific file is looked up and merged with the default file by default
  /// (tauri.macos.conf.json, tauri.linux.conf.json, tauri.windows.conf.json, tauri.android.conf.json and tauri.ios.conf.json)
  /// but you can use this for more specific use cases such as different build flavors.
  #[clap(short, long)]
  pub config: Vec<ConfigValue>,
}

#[derive(Subcommand)]
enum Commands {
  Init(InitOptions),
  Dev(dev::Options),
  Build(build::Options),
  Run(run::Options),
  #[clap(hide(true))]
  XcodeScript(xcode_script::Options),
}

pub fn command(cli: Cli, verbosity: u8) -> Result<()> {
  let noise_level = NoiseLevel::from_occurrences(verbosity as u64);
  match cli.command {
    Commands::Init(options) => init_command(
      MobileTarget::Ios,
      options.ci,
      options.reinstall_deps,
      options.skip_targets_install,
      options.config,
    )?,
    Commands::Dev(options) => dev::command(options, noise_level)?,
    Commands::Build(options) => build::command(options, noise_level).map(|_| ())?,
    Commands::Run(options) => run::command(options, noise_level)?,
    Commands::XcodeScript(options) => xcode_script::command(options)?,
  }

  Ok(())
}

pub fn get_config(
  app: &App,
  tauri_config: &TauriConfig,
  features: &[String],
  cli_options: &CliOptions,
  tauri_dir: &Path,
) -> Result<(AppleConfig, AppleMetadata)> {
  let mut ios_options = cli_options.clone();
  ios_options.features.extend_from_slice(features);

  let bundle_version = if let Some(bundle_version) = tauri_config
    .bundle
    .ios
    .bundle_version
    .clone()
    .or_else(|| tauri_config.version.clone())
  {
    // if it's a semver string, we must strip the prerelease tag
    if let Ok(mut version) = semver::Version::from_str(&bundle_version) {
      if !version.pre.is_empty() {
        log::warn!("CFBundleVersion cannot have prerelease tag; stripping from {bundle_version}");
        strip_semver_prerelease_tag(&mut version)?;
      }
      // correctly serialize version - cannot contain `+` as build metadata separator
      Some(format!(
        "{}.{}.{}{}",
        version.major,
        version.minor,
        version.patch,
        if version.build.is_empty() {
          "".to_string()
        } else {
          format!(".{}", version.build.as_str())
        }
      ))
    } else {
      // let it go as is - cargo-mobile2 will validate it
      Some(bundle_version)
    }
  } else {
    None
  };
  let full_bundle_version_short = if let Some(app_version) = &tauri_config.version {
    if let Ok(mut version) = semver::Version::from_str(app_version) {
      if !version.pre.is_empty() {
        log::warn!(
          "CFBundleShortVersionString cannot have prerelease tag; stripping from {app_version}"
        );
        strip_semver_prerelease_tag(&mut version)?;
      }
      // correctly serialize version - cannot contain `+` as build metadata separator
      Some(format!(
        "{}.{}.{}{}",
        version.major,
        version.minor,
        version.patch,
        if version.build.is_empty() {
          "".to_string()
        } else {
          format!(".{}", version.build.as_str())
        }
      ))
    } else {
      // let it go as is - cargo-mobile2 will validate it
      Some(app_version.clone())
    }
  } else {
    bundle_version.clone()
  };
  let bundle_version_short = if let Some(full_version) = full_bundle_version_short.as_deref() {
    let mut s = full_version.split('.');
    let short_version = format!(
      "{}.{}.{}",
      s.next().unwrap_or("0"),
      s.next().unwrap_or("0"),
      s.next().unwrap_or("0")
    );

    if short_version != full_version {
      log::warn!(
        "{full_version:?} is not a valid CFBundleShortVersionString since it must contain exactly three dot separated integers; setting it to {short_version} instead"
      );
    }

    Some(short_version)
  } else {
    None
  };

  let raw = RawAppleConfig {
    development_team: std::env::var(APPLE_DEVELOPMENT_TEAM_ENV_VAR_NAME)
        .ok()
        .or_else(|| tauri_config.bundle.ios.development_team.clone())
        .or_else(|| {
          let teams = find_development_teams().unwrap_or_default();
          match teams.len() {
            0 => {
              log::warn!("No code signing certificates found. You must add one and set the certificate development team ID on the `bundle > iOS > developmentTeam` config value or the `{APPLE_DEVELOPMENT_TEAM_ENV_VAR_NAME}` environment variable. To list the available certificates, run `tauri info`.");
              None
            }
            1 => None,
            _ => {
              log::warn!("You must set the code signing certificate development team ID on the `bundle > iOS > developmentTeam` config value or the `{APPLE_DEVELOPMENT_TEAM_ENV_VAR_NAME}` environment variable. Available certificates: {}", teams.iter().map(|t| format!("{} (ID: {})", t.name, t.id)).collect::<Vec<String>>().join(", "));
              None
            }
          }
        }),
    ios_features: Some(ios_options.features.clone()),
    bundle_version,
    bundle_version_short,
    ios_version: Some(tauri_config.bundle.ios.minimum_system_version.clone()),
    ..Default::default()
  };
  let config = AppleConfig::from_raw(app.clone(), Some(raw))
    .context("failed to create Apple configuration")?;

  let mut vendor_frameworks = Vec::new();
  let mut frameworks = Vec::new();
  for framework in tauri_config
    .bundle
    .ios
    .frameworks
    .clone()
    .unwrap_or_default()
  {
    let framework_path = Path::new(&framework);
    let ext = framework_path.extension().unwrap_or_default();
    if ext.is_empty() {
      frameworks.push(framework);
    } else if ext == "framework" {
      frameworks.push(
        framework_path
          .file_stem()
          .unwrap()
          .to_string_lossy()
          .to_string(),
      );
    } else {
      vendor_frameworks.push(
        relativize_path(tauri_dir.join(framework_path), config.project_dir())
          .to_string_lossy()
          .to_string(),
      );
    }
  }

  let metadata = AppleMetadata {
    supported: true,
    ios: ApplePlatform {
      cargo_args: Some(ios_options.args),
      features: Some(ios_options.features),
      frameworks: Some(frameworks),
      vendor_frameworks: Some(vendor_frameworks),
      ..Default::default()
    },
    macos: Default::default(),
  };

  unsafe { set_var("TAURI_IOS_PROJECT_PATH", config.project_dir()) };
  unsafe { set_var("TAURI_IOS_APP_NAME", config.app().name()) };

  Ok((config, metadata))
}

fn connected_device_prompt<'a>(env: &'_ Env, target: Option<&str>) -> Result<Device<'a>> {
  let device_list = device::list_devices(env).map_err(|cause| {
    Error::GenericError(format!("Failed to detect connected iOS devices: {cause}"))
  })?;
  if !device_list.is_empty() {
    let device = if let Some(t) = target {
      let (device, score) = device_list
        .into_iter()
        .rev()
        .map(|d| {
          let score = best_match(t, d.name()).map_or(0, |m| m.score());
          (d, score)
        })
        .max_by_key(|(_, score)| *score)
        // we already checked the list is not empty
        .unwrap();
      if score > MIN_DEVICE_MATCH_SCORE {
        device
      } else {
        crate::error::bail!("Could not find an iOS device matching {t}")
      }
    } else {
      let index = if device_list.len() > 1 {
        prompt::list(
          concat!("Detected ", "iOS", " devices"),
          device_list.iter(),
          "device",
          None,
          "Device",
        )
        .context("failed to prompt for device")?
      } else {
        0
      };
      device_list.into_iter().nth(index).unwrap()
    };
    println!(
      "Detected connected device: {} with target {:?}",
      device,
      device.target().triple,
    );

    Ok(device)
  } else {
    crate::error::bail!("No connected iOS devices detected")
  }
}

#[derive(Default, Deserialize)]
struct InstalledRuntimesList {
  runtimes: Vec<InstalledRuntime>,
}

#[derive(Deserialize)]
struct InstalledRuntime {
  name: String,
}

fn simulator_prompt(env: &'_ Env, target: Option<&str>) -> Result<device::Simulator> {
  let simulator_list = device::list_simulators(env).map_err(|cause| {
    Error::GenericError(format!(
      "Failed to detect connected iOS Simulator devices: {cause}"
    ))
  })?;
  if !simulator_list.is_empty() {
    let device = if let Some(t) = target {
      let (device, score) = simulator_list
        .into_iter()
        .rev()
        .map(|d| {
          let score = best_match(t, d.name()).map_or(0, |m| m.score());
          (d, score)
        })
        .max_by_key(|(_, score)| *score)
        // we already checked the list is not empty
        .unwrap();
      if score > MIN_DEVICE_MATCH_SCORE {
        device
      } else {
        crate::error::bail!("Could not find an iOS Simulator matching {t}")
      }
    } else if simulator_list.len() > 1 {
      let index = prompt::list(
        concat!("Detected ", "iOS", " simulators"),
        simulator_list.iter(),
        "simulator",
        None,
        "Simulator",
      )
      .context("failed to prompt for simulator")?;
      simulator_list.into_iter().nth(index).unwrap()
    } else {
      simulator_list.into_iter().next().unwrap()
    };
    Ok(device)
  } else {
    log::warn!("No available iOS Simulator detected");
    let install_ios = crate::helpers::prompts::confirm(
      "Would you like to install the latest iOS runtime?",
      Some(false),
    )
    .unwrap_or_default();
    if install_ios {
      duct::cmd("xcodebuild", ["-downloadPlatform", "iOS"])
        .stdout_file(os_pipe::dup_stdout().unwrap())
        .stderr_file(os_pipe::dup_stderr().unwrap())
        .run()
        .map_err(|e| Error::CommandFailed {
          command: "xcodebuild -downloadPlatform iOS".to_string(),
          error: e,
        })?;
      return simulator_prompt(env, target);
    }
    crate::error::bail!("No available iOS Simulator detected")
  }
}

fn device_prompt<'a>(env: &'_ Env, target: Option<&str>) -> Result<Device<'a>> {
  if let Ok(device) = connected_device_prompt(env, target) {
    Ok(device)
  } else {
    let simulator = simulator_prompt(env, target)?;
    log::info!("Starting simulator {}", simulator.name());
    simulator
      .start_detached(env)
      .context("failed to start simulator")?;
    Ok(simulator.into())
  }
}

/// Checks that Xcode has what the given target SDKs need.
/// Device builds (`iphoneos`) need only the iPhoneOS SDK; anything else also needs a simulator runtime.
fn ensure_ios_requirements_installed<'a>(sdks: impl IntoIterator<Item = &'a str>) -> Result<()> {
  if sdks.into_iter().all(|sdk| sdk == "iphoneos") {
    ensure_iphoneos_sdk_installed()
  } else {
    ensure_ios_runtime_installed()
  }
}

fn ensure_iphoneos_sdk_installed() -> Result<()> {
  let output = duct::cmd("xcrun", ["--sdk", "iphoneos", "--show-sdk-path"])
    .stdout_capture()
    .stderr_capture()
    .unchecked()
    .run()
    .map_err(|e| Error::CommandFailed {
      command: "xcrun --sdk iphoneos --show-sdk-path".to_string(),
      error: e,
    })?;
  if !output.status.success() {
    crate::error::bail!(
      "the iPhoneOS SDK was not found: {}\nmake sure Xcode is installed and selected with `sudo xcode-select --switch /Applications/Xcode.app`",
      String::from_utf8_lossy(&output.stderr).trim()
    );
  }
  Ok(())
}

fn ensure_ios_runtime_installed() -> Result<()> {
  let installed_platforms_json = duct::cmd("xcrun", ["simctl", "list", "runtimes", "--json"])
    .read()
    .map_err(|e| Error::CommandFailed {
      command: "xcrun simctl list runtimes --json".to_string(),
      error: e,
    })?;
  let installed_platforms: InstalledRuntimesList =
    serde_json::from_str(&installed_platforms_json).unwrap_or_default();
  if !installed_platforms
    .runtimes
    .iter()
    .any(|r| r.name.starts_with("iOS"))
  {
    log::warn!("iOS platform not installed");
    let install_ios = crate::helpers::prompts::confirm(
      "Would you like to install the latest iOS runtime?",
      Some(false),
    )
    .unwrap_or_default();
    if install_ios {
      duct::cmd("xcodebuild", ["-downloadPlatform", "iOS"])
        .stdout_file(os_pipe::dup_stdout().unwrap())
        .stderr_file(os_pipe::dup_stderr().unwrap())
        .run()
        .map_err(|e| Error::CommandFailed {
          command: "xcodebuild -downloadPlatform iOS".to_string(),
          error: e,
        })?;
    } else {
      crate::error::bail!("iOS platform not installed");
    }
  }
  Ok(())
}

fn detect_target_ok<'a>(env: &Env) -> Option<&'a Target<'a>> {
  device_prompt(env, None).map(|device| device.target()).ok()
}

fn open_and_wait(config: &AppleConfig, env: &Env) -> ! {
  log::info!("Opening Xcode");
  if let Err(e) = os::open_file_with("Xcode", config.project_dir(), env) {
    log::error!("{e}");
  }
  loop {
    sleep(Duration::from_secs(24 * 60 * 60));
  }
}

fn inject_resources(config: &AppleConfig, tauri_config: &TauriConfig) -> Result<()> {
  let asset_dir = config.project_dir().join(DEFAULT_ASSET_DIR);
  create_dir_all(&asset_dir).fs_context("failed to create asset directory", asset_dir.clone())?;

  let resources = match &tauri_config.bundle.resources {
    Some(BundleResources::List(paths)) => Some(ResourcePaths::new(paths.as_slice(), true)),
    Some(BundleResources::Map(map)) => Some(ResourcePaths::from_map(map, true)),
    None => None,
  };
  if let Some(resources) = resources {
    for resource in resources.iter() {
      let resource = resource.context("failed to get resource")?;
      let dest = asset_dir.join(resource.target());
      crate::helpers::fs::copy_file(resource.path(), dest)?;
    }
  }

  Ok(())
}

pub fn signing_from_env() -> Result<(
  Option<tauri_macos_sign::Keychain>,
  Option<tauri_macos_sign::ProvisioningProfile>,
)> {
  let keychain = match (
    var_os("IOS_CERTIFICATE"),
    var_os("IOS_CERTIFICATE_PASSWORD"),
  ) {
    (Some(certificate), Some(certificate_password)) => {
      log::info!("Reading iOS certificates from ");
      tauri_macos_sign::Keychain::with_certificate(&certificate, &certificate_password)
        .map(Some)
        .map_err(Box::new)?
    }
    (Some(_), None) => {
      log::warn!(
        "The IOS_CERTIFICATE environment variable is set but not IOS_CERTIFICATE_PASSWORD. Ignoring the certificate..."
      );
      None
    }
    _ => None,
  };

  let provisioning_profile = if let Some(provisioning_profile) = var_os("IOS_MOBILE_PROVISION") {
    tauri_macos_sign::ProvisioningProfile::from_base64(&provisioning_profile)
      .map(Some)
      .map_err(Box::new)?
  } else {
    if keychain.is_some() {
      log::warn!(
        "You have provided an iOS certificate via environment variables but the IOS_MOBILE_PROVISION environment variable is not set. This will fail when signing unless the profile is set in your Xcode project."
      );
    }
    None
  };

  Ok((keychain, provisioning_profile))
}

pub struct ProjectConfig {
  pub code_sign_identity: Option<String>,
  pub team_id: Option<String>,
  pub provisioning_profile_uuid: Option<String>,
}

pub fn project_config(
  keychain: Option<&tauri_macos_sign::Keychain>,
  provisioning_profile: Option<&tauri_macos_sign::ProvisioningProfile>,
) -> Result<ProjectConfig> {
  Ok(ProjectConfig {
    code_sign_identity: keychain.map(|k| k.signing_identity()),
    team_id: keychain.and_then(|k| k.team_id().map(ToString::to_string)),
    provisioning_profile_uuid: provisioning_profile.and_then(|p| p.uuid().ok()),
  })
}

pub fn load_pbxproj(config: &AppleConfig) -> Result<pbxproj::Pbxproj> {
  pbxproj::parse(
    config
      .project_dir()
      .join(format!("{}.xcodeproj", config.app().name()))
      .join("project.pbxproj"),
  )
}

pub fn synchronize_project_config(
  config: &AppleConfig,
  tauri_config: &ConfigMetadata,
  pbxproj: &mut pbxproj::Pbxproj,
  export_options_plist: &mut plist::Dictionary,
  project_config: &ProjectConfig,
  debug: bool,
) -> Result<()> {
  // use the same sanitized identifier as the Xcode project template and export options
  let identifier = config.app().identifier();
  let product_name = tauri_config.product_name.clone();

  let project_manual_signing = project_config.code_sign_identity.is_some()
    || project_config.provisioning_profile_uuid.is_some();

  if let Some(xc_configuration_list) = pbxproj
    .xc_configuration_list
    .clone()
    .into_values()
    .find(|l| l.comment.contains("_iOS"))
  {
    for build_configuration_ref in xc_configuration_list.build_configurations {
      if project_manual_signing {
        pbxproj.set_build_settings(&build_configuration_ref.id, "CODE_SIGN_STYLE", "Manual");
      }

      if let Some(team) = config.development_team() {
        let team = pbxproj::quote(team);
        pbxproj.set_build_settings(&build_configuration_ref.id, "DEVELOPMENT_TEAM", &team);
      }

      pbxproj.set_build_settings(
        &build_configuration_ref.id,
        "PRODUCT_BUNDLE_IDENTIFIER",
        identifier,
      );

      if let Some(product_name) = &product_name {
        pbxproj.set_build_settings(
          &build_configuration_ref.id,
          "PRODUCT_NAME",
          &pbxproj::quote(product_name),
        );
      }

      if let Some(identity) = &project_config.code_sign_identity {
        let identity = pbxproj::quote(identity);
        pbxproj.set_build_settings(&build_configuration_ref.id, "CODE_SIGN_IDENTITY", &identity);
        pbxproj.set_build_settings(
          &build_configuration_ref.id,
          "\"CODE_SIGN_IDENTITY[sdk=iphoneos*]\"",
          &identity,
        );
      }

      if let Some(id) = &project_config.team_id {
        let id = pbxproj::quote(id);
        pbxproj.set_build_settings(&build_configuration_ref.id, "DEVELOPMENT_TEAM", &id);
        pbxproj.set_build_settings(
          &build_configuration_ref.id,
          "\"DEVELOPMENT_TEAM[sdk=iphoneos*]\"",
          &id,
        );
      }

      if let Some(profile_uuid) = &project_config.provisioning_profile_uuid {
        let profile_uuid = pbxproj::quote(profile_uuid);
        pbxproj.set_build_settings(
          &build_configuration_ref.id,
          "PROVISIONING_PROFILE_SPECIFIER",
          &profile_uuid,
        );
        pbxproj.set_build_settings(
          &build_configuration_ref.id,
          "\"PROVISIONING_PROFILE_SPECIFIER[sdk=iphoneos*]\"",
          &profile_uuid,
        );
      }
    }
  }

  let build_configuration = {
    if let Some(xc_configuration_list) = pbxproj
      .xc_configuration_list
      .clone()
      .into_values()
      .find(|l| l.comment.contains("_iOS"))
    {
      let mut configuration = None;
      let target = if debug { "debug" } else { "release" };
      for build_configuration_ref in xc_configuration_list.build_configurations {
        if build_configuration_ref.comments.contains(target) {
          configuration = pbxproj
            .xc_build_configuration
            .get(&build_configuration_ref.id);
          break;
        }
      }

      configuration
    } else {
      None
    }
  };

  if let Some(build_configuration) = build_configuration {
    synchronize_export_options(
      identifier,
      build_configuration,
      export_options_plist,
      project_config,
    );
  }

  Ok(())
}

fn synchronize_export_options(
  identifier: &str,
  build_configuration: &pbxproj::XCBuildConfiguration,
  export_options_plist: &mut plist::Dictionary,
  project_config: &ProjectConfig,
) {
  let signing_style = build_configuration
    .get_build_setting("CODE_SIGN_STYLE")
    .map(|style| pbxproj::unquote(&style.value).to_lowercase());
  let manual_signing = project_config.code_sign_identity.is_some()
    || project_config.provisioning_profile_uuid.is_some()
    || signing_style.as_deref() == Some("manual");

  export_options_plist.insert(
    "signingStyle".to_string(),
    signing_style
      .unwrap_or_else(|| "automatic".to_string())
      .into(),
  );

  if manual_signing {
    // values coming from the signing environment variables were just written to the pbxproj
    // and must win, but values only read from the Xcode project must not override
    // the user's ExportOptions.plist, which may intentionally re-sign the archive for distribution
    if let Some(identity) = build_configuration
      .get_build_setting("\"CODE_SIGN_IDENTITY[sdk=iphoneos*]\"")
      .or_else(|| build_configuration.get_build_setting("CODE_SIGN_IDENTITY"))
      && (project_config.code_sign_identity.is_some()
        || !export_options_plist.contains_key("signingCertificate"))
    {
      export_options_plist.insert(
        "signingCertificate".to_string(),
        pbxproj::unquote(&identity.value).into(),
      );
    }

    let profile_uuid = project_config
      .provisioning_profile_uuid
      .clone()
      .or_else(|| {
        build_configuration
          .get_build_setting("\"PROVISIONING_PROFILE_SPECIFIER[sdk=iphoneos*]\"")
          .or_else(|| build_configuration.get_build_setting("PROVISIONING_PROFILE_SPECIFIER"))
          .map(|setting| pbxproj::unquote(&setting.value))
      });
    if let Some(profile_uuid) = profile_uuid {
      // merge with the existing map so profiles for app extensions are kept
      let mut provisioning_profiles = export_options_plist
        .remove("provisioningProfiles")
        .and_then(|profiles| profiles.into_dictionary())
        .unwrap_or_default();
      if project_config.provisioning_profile_uuid.is_some()
        || !provisioning_profiles.contains_key(identifier)
      {
        provisioning_profiles.insert(identifier.to_string(), profile_uuid.into());
      }
      export_options_plist.insert(
        "provisioningProfiles".to_string(),
        provisioning_profiles.into(),
      );
    }
  }

  if let Some(id) = build_configuration
    .get_build_setting("\"DEVELOPMENT_TEAM[sdk=iphoneos*]\"")
    .or_else(|| build_configuration.get_build_setting("DEVELOPMENT_TEAM"))
  {
    export_options_plist.insert("teamID".to_string(), pbxproj::unquote(&id.value).into());
  }
}

/// Ensures that if `UIApplicationSceneManifest` is present in an iOS `Info.plist`,
/// `UISceneConfigurations` contains a non-empty `UIWindowSceneSessionRoleApplication` entry.
///
/// Starting with the iOS 27 SDK, UIKit's launch-time validator traps if `UIApplicationSceneManifest`
/// is declared with an empty `UISceneConfigurations` dictionary. Injecting tao's default
/// `TaoSceneDelegate` entry satisfies the static validator without forcing scene adoption on apps
/// that have not declared `UIApplicationSceneManifest`.
fn ensure_default_scene_configuration(info_plist: &mut plist::Value) {
  let Some(scene_manifest) = info_plist
    .as_dictionary_mut()
    .and_then(|dict| dict.get_mut("UIApplicationSceneManifest"))
    .and_then(|value| value.as_dictionary_mut())
  else {
    return;
  };

  if !scene_manifest.contains_key("UISceneConfigurations") {
    scene_manifest.insert(
      "UISceneConfigurations".into(),
      plist::Value::Dictionary(plist::Dictionary::new()),
    );
  }

  let Some(scene_configurations) = scene_manifest
    .get_mut("UISceneConfigurations")
    .and_then(|value| value.as_dictionary_mut())
  else {
    return;
  };

  let needs_default_application_role =
    match scene_configurations.get("UIWindowSceneSessionRoleApplication") {
      None => true,
      Some(plist::Value::Array(entries)) => entries.is_empty(),
      Some(_) => false,
    };

  if needs_default_application_role {
    let mut default_scene = plist::Dictionary::new();
    default_scene.insert(
      "UISceneConfigurationName".into(),
      "Default Configuration".into(),
    );
    default_scene.insert("UISceneDelegateClassName".into(), "TaoSceneDelegate".into());
    scene_configurations.insert(
      "UIWindowSceneSessionRoleApplication".into(),
      plist::Value::Array(vec![plist::Value::Dictionary(default_scene)]),
    );
  }
}

#[cfg(test)]
mod tests {
  use super::{ProjectConfig, ensure_default_scene_configuration, synchronize_export_options};
  use crate::helpers::pbxproj;

  const IDENTIFIER: &str = "com.tauri.test";
  const RELEASE_CONFIGURATION_ID: &str = "DB_0E254D0FD84970B57F6410";

  /// Parses the fixture with the manual signing settings from the issue written into the release
  /// configuration, so quoted values with spaces go through the real pbxproj parser.
  fn manual_signing_pbxproj(dir: &std::path::Path) -> pbxproj::Pbxproj {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("tests")
      .join("fixtures")
      .join("pbxproj")
      .join("project.pbxproj");
    let contents = std::fs::read_to_string(fixture).unwrap();

    let release_start = contents
      .find(&format!("{RELEASE_CONFIGURATION_ID} /* release */ = {{"))
      .unwrap();
    let (before, release) = contents.split_at(release_start);
    let release = release.replacen(
      "\t\t\t\tCODE_SIGN_IDENTITY = \"iPhone Developer\";\n",
      "\t\t\t\tCODE_SIGN_IDENTITY = \"Apple Distribution: Name (TEAM)\";\n\t\t\t\tCODE_SIGN_STYLE = Manual;\n\t\t\t\tPROVISIONING_PROFILE_SPECIFIER = \"Profile Name With Spaces\";\n",
      1,
    );

    let path = dir.join("project.pbxproj");
    std::fs::write(&path, format!("{before}{release}")).unwrap();
    pbxproj::parse(path).unwrap()
  }

  fn no_env_signing() -> ProjectConfig {
    ProjectConfig {
      code_sign_identity: None,
      team_id: None,
      provisioning_profile_uuid: None,
    }
  }

  fn string<'a>(options: &'a plist::Dictionary, key: &str) -> Option<&'a str> {
    options.get(key).and_then(|v| v.as_string())
  }

  fn profile<'a>(options: &'a plist::Dictionary, bundle_id: &str) -> Option<&'a str> {
    options
      .get("provisioningProfiles")
      .and_then(|v| v.as_dictionary())
      .and_then(|profiles| profiles.get(bundle_id))
      .and_then(|v| v.as_string())
  }

  #[test]
  fn uses_manual_signing_settings_from_pbxproj_for_export_options() {
    let dir = tempfile::tempdir().unwrap();
    let pbxproj = manual_signing_pbxproj(dir.path());
    let build_configuration = &pbxproj.xc_build_configuration[RELEASE_CONFIGURATION_ID];

    let mut export_options = plist::Dictionary::new();
    synchronize_export_options(
      IDENTIFIER,
      build_configuration,
      &mut export_options,
      &no_env_signing(),
    );

    assert_eq!(string(&export_options, "signingStyle"), Some("manual"));
    assert_eq!(
      string(&export_options, "signingCertificate"),
      Some("Apple Distribution: Name (TEAM)")
    );
    assert_eq!(string(&export_options, "teamID"), Some("Q93MBH6S2F"));
    assert_eq!(
      profile(&export_options, IDENTIFIER),
      Some("Profile Name With Spaces")
    );
  }

  #[test]
  fn pbxproj_signing_does_not_override_user_export_options() {
    let dir = tempfile::tempdir().unwrap();
    let pbxproj = manual_signing_pbxproj(dir.path());
    let build_configuration = &pbxproj.xc_build_configuration[RELEASE_CONFIGURATION_ID];

    // the user re-signs for distribution and ships an app extension
    let mut user_profiles = plist::Dictionary::new();
    user_profiles.insert(IDENTIFIER.into(), "User App Profile".into());
    user_profiles.insert(format!("{IDENTIFIER}.widget"), "User Widget Profile".into());
    let mut export_options = plist::Dictionary::new();
    export_options.insert("signingCertificate".into(), "iOS Distribution".into());
    export_options.insert("provisioningProfiles".into(), user_profiles.into());

    synchronize_export_options(
      IDENTIFIER,
      build_configuration,
      &mut export_options,
      &no_env_signing(),
    );

    assert_eq!(
      string(&export_options, "signingCertificate"),
      Some("iOS Distribution")
    );
    assert_eq!(
      profile(&export_options, IDENTIFIER),
      Some("User App Profile")
    );
    assert_eq!(
      profile(&export_options, &format!("{IDENTIFIER}.widget")),
      Some("User Widget Profile")
    );
  }

  #[test]
  fn env_signing_overrides_user_export_options() {
    let dir = tempfile::tempdir().unwrap();
    let mut pbxproj = manual_signing_pbxproj(dir.path());
    // synchronize_project_config writes the env signing values to the pbxproj before this runs
    pbxproj.set_build_settings(
      RELEASE_CONFIGURATION_ID,
      "CODE_SIGN_IDENTITY",
      &pbxproj::quote("Apple Distribution: Env (TEAM)"),
    );
    let build_configuration = &pbxproj.xc_build_configuration[RELEASE_CONFIGURATION_ID];

    let mut user_profiles = plist::Dictionary::new();
    user_profiles.insert(IDENTIFIER.into(), "User App Profile".into());
    user_profiles.insert(format!("{IDENTIFIER}.widget"), "User Widget Profile".into());
    let mut export_options = plist::Dictionary::new();
    export_options.insert("signingCertificate".into(), "iOS Distribution".into());
    export_options.insert("provisioningProfiles".into(), user_profiles.into());

    synchronize_export_options(
      IDENTIFIER,
      build_configuration,
      &mut export_options,
      &ProjectConfig {
        code_sign_identity: Some("Apple Distribution: Env (TEAM)".into()),
        team_id: None,
        provisioning_profile_uuid: Some("env-profile-uuid".into()),
      },
    );

    assert_eq!(
      string(&export_options, "signingCertificate"),
      Some("Apple Distribution: Env (TEAM)")
    );
    assert_eq!(
      profile(&export_options, IDENTIFIER),
      Some("env-profile-uuid")
    );
    assert_eq!(
      profile(&export_options, &format!("{IDENTIFIER}.widget")),
      Some("User Widget Profile")
    );
  }

  #[test]
  fn automatic_signing_does_not_export_certificate_or_profiles() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("tests")
      .join("fixtures")
      .join("pbxproj")
      .join("project.pbxproj");
    let pbxproj = pbxproj::parse(fixture).unwrap();
    let build_configuration = &pbxproj.xc_build_configuration[RELEASE_CONFIGURATION_ID];

    let mut export_options = plist::Dictionary::new();
    synchronize_export_options(
      IDENTIFIER,
      build_configuration,
      &mut export_options,
      &no_env_signing(),
    );

    assert_eq!(string(&export_options, "signingStyle"), Some("automatic"));
    assert!(!export_options.contains_key("signingCertificate"));
    assert!(!export_options.contains_key("provisioningProfiles"));
    assert_eq!(string(&export_options, "teamID"), Some("Q93MBH6S2F"));
  }

  fn expected_default_application_scenes() -> plist::Value {
    let mut default_scene = plist::Dictionary::new();
    default_scene.insert(
      "UISceneConfigurationName".into(),
      "Default Configuration".into(),
    );
    default_scene.insert("UISceneDelegateClassName".into(), "TaoSceneDelegate".into());
    plist::Value::Array(vec![plist::Value::Dictionary(default_scene)])
  }

  #[test]
  fn scene_configuration_leaves_plist_without_manifest_unchanged() {
    let mut dict = plist::Dictionary::new();
    dict.insert("CFBundleName".into(), "MyApp".into());
    let original = plist::Value::Dictionary(dict);
    let mut info_plist = original.clone();

    ensure_default_scene_configuration(&mut info_plist);

    assert_eq!(info_plist, original);
  }

  #[test]
  fn scene_configuration_injects_default_into_empty_scene_configurations() {
    let mut manifest = plist::Dictionary::new();
    manifest.insert("UIApplicationSupportsMultipleScenes".into(), true.into());
    manifest.insert(
      "UISceneConfigurations".into(),
      plist::Value::Dictionary(plist::Dictionary::new()),
    );
    let mut root = plist::Dictionary::new();
    root.insert(
      "UIApplicationSceneManifest".into(),
      plist::Value::Dictionary(manifest),
    );
    let mut info_plist = plist::Value::Dictionary(root);

    ensure_default_scene_configuration(&mut info_plist);

    let manifest = info_plist
      .as_dictionary()
      .unwrap()
      .get("UIApplicationSceneManifest")
      .unwrap()
      .as_dictionary()
      .unwrap();
    assert_eq!(
      manifest
        .get("UIApplicationSupportsMultipleScenes")
        .and_then(|v| v.as_boolean()),
      Some(true)
    );
    let configs = manifest
      .get("UISceneConfigurations")
      .unwrap()
      .as_dictionary()
      .unwrap();
    assert_eq!(
      configs.get("UIWindowSceneSessionRoleApplication"),
      Some(&expected_default_application_scenes())
    );
  }

  #[test]
  fn scene_configuration_creates_missing_scene_configurations_dict() {
    let mut manifest = plist::Dictionary::new();
    manifest.insert("UIApplicationSupportsMultipleScenes".into(), true.into());
    let mut root = plist::Dictionary::new();
    root.insert(
      "UIApplicationSceneManifest".into(),
      plist::Value::Dictionary(manifest),
    );
    let mut info_plist = plist::Value::Dictionary(root);

    ensure_default_scene_configuration(&mut info_plist);

    let configs = info_plist
      .as_dictionary()
      .unwrap()
      .get("UIApplicationSceneManifest")
      .unwrap()
      .as_dictionary()
      .unwrap()
      .get("UISceneConfigurations")
      .unwrap()
      .as_dictionary()
      .unwrap();
    assert_eq!(
      configs.get("UIWindowSceneSessionRoleApplication"),
      Some(&expected_default_application_scenes())
    );
  }

  #[test]
  fn scene_configuration_populates_empty_application_role_array() {
    let mut configs = plist::Dictionary::new();
    configs.insert(
      "UIWindowSceneSessionRoleApplication".into(),
      plist::Value::Array(Vec::new()),
    );
    let mut manifest = plist::Dictionary::new();
    manifest.insert(
      "UISceneConfigurations".into(),
      plist::Value::Dictionary(configs),
    );
    let mut root = plist::Dictionary::new();
    root.insert(
      "UIApplicationSceneManifest".into(),
      plist::Value::Dictionary(manifest),
    );
    let mut info_plist = plist::Value::Dictionary(root);

    ensure_default_scene_configuration(&mut info_plist);

    let configs = info_plist
      .as_dictionary()
      .unwrap()
      .get("UIApplicationSceneManifest")
      .unwrap()
      .as_dictionary()
      .unwrap()
      .get("UISceneConfigurations")
      .unwrap()
      .as_dictionary()
      .unwrap();
    assert_eq!(
      configs.get("UIWindowSceneSessionRoleApplication"),
      Some(&expected_default_application_scenes())
    );
  }

  #[test]
  fn scene_configuration_preserves_custom_application_role() {
    let mut custom_scene = plist::Dictionary::new();
    custom_scene.insert("UISceneConfigurationName".into(), "Custom".into());
    custom_scene.insert(
      "UISceneDelegateClassName".into(),
      "CustomSceneDelegate".into(),
    );
    let custom_roles = plist::Value::Array(vec![plist::Value::Dictionary(custom_scene)]);

    let mut configs = plist::Dictionary::new();
    configs.insert(
      "UIWindowSceneSessionRoleApplication".into(),
      custom_roles.clone(),
    );
    let mut manifest = plist::Dictionary::new();
    manifest.insert(
      "UISceneConfigurations".into(),
      plist::Value::Dictionary(configs),
    );
    let mut root = plist::Dictionary::new();
    root.insert(
      "UIApplicationSceneManifest".into(),
      plist::Value::Dictionary(manifest),
    );
    let mut info_plist = plist::Value::Dictionary(root);

    ensure_default_scene_configuration(&mut info_plist);

    let configs = info_plist
      .as_dictionary()
      .unwrap()
      .get("UIApplicationSceneManifest")
      .unwrap()
      .as_dictionary()
      .unwrap()
      .get("UISceneConfigurations")
      .unwrap()
      .as_dictionary()
      .unwrap();
    assert_eq!(
      configs.get("UIWindowSceneSessionRoleApplication"),
      Some(&custom_roles)
    );
  }

  #[test]
  fn scene_configuration_preserves_sibling_roles() {
    let mut external_scene = plist::Dictionary::new();
    external_scene.insert("UISceneConfigurationName".into(), "External".into());
    let external_roles = plist::Value::Array(vec![plist::Value::Dictionary(external_scene)]);

    let mut configs = plist::Dictionary::new();
    configs.insert(
      "UIWindowSceneSessionRoleExternalDisplay".into(),
      external_roles.clone(),
    );
    let mut manifest = plist::Dictionary::new();
    manifest.insert(
      "UISceneConfigurations".into(),
      plist::Value::Dictionary(configs),
    );
    let mut root = plist::Dictionary::new();
    root.insert(
      "UIApplicationSceneManifest".into(),
      plist::Value::Dictionary(manifest),
    );
    let mut info_plist = plist::Value::Dictionary(root);

    ensure_default_scene_configuration(&mut info_plist);

    let configs = info_plist
      .as_dictionary()
      .unwrap()
      .get("UIApplicationSceneManifest")
      .unwrap()
      .as_dictionary()
      .unwrap()
      .get("UISceneConfigurations")
      .unwrap()
      .as_dictionary()
      .unwrap();
    assert_eq!(
      configs.get("UIWindowSceneSessionRoleExternalDisplay"),
      Some(&external_roles)
    );
    assert_eq!(
      configs.get("UIWindowSceneSessionRoleApplication"),
      Some(&expected_default_application_scenes())
    );
  }

  #[test]
  fn scene_configuration_xml_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let plist_path = dir.path().join("Info.plist");
    std::fs::write(
      &plist_path,
      r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>UIApplicationSceneManifest</key>
  <dict>
    <key>UIApplicationSupportsMultipleScenes</key>
    <true/>
    <key>UISceneConfigurations</key>
    <dict/>
  </dict>
</dict>
</plist>
"#,
    )
    .unwrap();

    let mut merged = crate::helpers::plist::merge_plist(vec![plist_path.clone().into()]).unwrap();
    ensure_default_scene_configuration(&mut merged);
    merged.to_file_xml(&plist_path).unwrap();

    let reloaded = plist::Value::from_file(&plist_path).unwrap();
    let manifest = reloaded
      .as_dictionary()
      .unwrap()
      .get("UIApplicationSceneManifest")
      .unwrap()
      .as_dictionary()
      .unwrap();
    assert_eq!(
      manifest
        .get("UIApplicationSupportsMultipleScenes")
        .and_then(|v| v.as_boolean()),
      Some(true)
    );
    let configs = manifest
      .get("UISceneConfigurations")
      .unwrap()
      .as_dictionary()
      .unwrap();
    assert_eq!(
      configs.get("UIWindowSceneSessionRoleApplication"),
      Some(&expected_default_application_scenes())
    );
  }
}
