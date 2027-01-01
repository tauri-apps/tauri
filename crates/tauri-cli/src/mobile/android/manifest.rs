// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use crate::{
  Result,
  error::{Context as _, ErrorExt as _},
  helpers::flock,
};
use cargo_mobile2::android::config::Config;
use std::{fs, io::Write, path::Path, process::Command};
use tauri_utils::write_if_changed;

const MANIFEST: &str = "AndroidManifest.xml";
const MERGE_SCRIPT: &str = include_str!("merge-manifest.gradle");
const SOURCE_SCRIPT: &str = "tauri.manifest.gradle";
const SOURCE_SCRIPT_MARKER: &str = "// This script is installed by the Tauri CLI.";
const APPLY_SCRIPT: &str = r#"apply(from = file("tauri.manifest.gradle"))"#;

/// Prepare the application manifest before running the Android project's Gradle build.
pub(in crate::mobile) fn prepare(config: &Config) -> Result<()> {
  prepare_manifest(
    config.app().root_dir(),
    &config.project_dir(),
    config.app().identifier(),
  )
}

fn prepare_manifest(tauri_dir: &Path, project_dir: &Path, namespace: &str) -> Result<()> {
  let overlay = tauri_dir.join(MANIFEST);
  let output_dir = project_dir.join(".gradle/tauri");

  if !overlay
    .try_exists()
    .fs_context("failed to check Android manifest overlay", &overlay)?
    && !output_dir.exists()
  {
    return Ok(());
  }

  let _lock = flock::open_rw(output_dir.join("manifest.lock"), "Android manifest")?;
  let output = output_dir.join(MANIFEST);
  if !overlay
    .try_exists()
    .fs_context("failed to check Android manifest overlay", &overlay)?
  {
    return remove_merged_manifest(&output);
  }

  let base = project_dir.join("app/src/main").join(MANIFEST);
  if !base.is_file() {
    crate::error::bail!(
      "Android manifest overlays require the default Gradle main manifest at {}",
      base.display()
    );
  }

  let merger_dir = output_dir.join("merger");
  fs::create_dir_all(&merger_dir).fs_context(
    "failed to create Android manifest merger directory",
    &merger_dir,
  )?;
  let settings = merger_dir.join("settings.gradle");
  write_if_changed(&settings, "rootProject.name = 'tauri-manifest-merger'\n").fs_context(
    "failed to write Android manifest merger settings",
    &settings,
  )?;
  let script = merger_dir.join("build.gradle");
  write_if_changed(&script, MERGE_SCRIPT)
    .fs_context("failed to write Android manifest merger script", &script)?;
  let temporary = tempfile::NamedTempFile::new_in(&output_dir)
    .fs_context("failed to create temporary Android manifest", &output_dir)?
    .into_temp_path();

  crate::mobile::ensure_gradlew(project_dir)?;
  let status = gradle(project_dir, &merger_dir)
    .args(["--quiet", "mergeTauriManifest"])
    .env("TAURI_MANIFEST_MAIN", dunce::simplified(&base))
    .env("TAURI_MANIFEST_OVERLAY", dunce::simplified(&overlay))
    .env("TAURI_MANIFEST_OUTPUT", dunce::simplified(&temporary))
    .env("TAURI_MANIFEST_NAMESPACE", namespace)
    .status()
    .with_context(|| {
      format!(
        "failed to run Android manifest merger for {}",
        overlay.display()
      )
    })?;
  if !status.success() {
    crate::error::bail!(
      "failed to merge Android manifest overlay {}",
      overlay.display()
    );
  }

  temporary.persist(&output).with_context(|| {
    format!(
      "failed to save merged Android manifest {}",
      output.display()
    )
  })?;

  install_source_script(&project_dir.join("app"))
}

fn gradle(project_dir: &Path, working_dir: &Path) -> Command {
  let wrapper = project_dir.join(if cfg!(windows) {
    "gradlew.bat"
  } else {
    "gradlew"
  });
  let mut command = Command::new(dunce::simplified(&wrapper));
  command.current_dir(dunce::simplified(working_dir));
  command
}

fn remove_merged_manifest(path: &Path) -> Result<()> {
  match fs::remove_file(path) {
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
    result => result.fs_context("failed to remove merged Android manifest", path),
  }
}

fn install_merge_script(app_dir: &Path) -> Result<()> {
  let script = app_dir.join(SOURCE_SCRIPT);
  let permissions = match fs::symlink_metadata(&script) {
    Ok(metadata) => {
      let original = if metadata.is_file() {
        fs::read_to_string(&script)
          .fs_context("failed to read Android manifest source script", &script)?
      } else {
        String::new()
      };
      if original == MERGE_SCRIPT {
        return Ok(());
      }
      if !original
        .lines()
        .take_while(|line| line.is_empty() || line.starts_with("//"))
        .any(|line| line == SOURCE_SCRIPT_MARKER)
      {
        crate::error::bail!(
          "cannot install the Tauri Android manifest hook because {} is already in use",
          script.display()
        );
      }
      Some(metadata.permissions())
    }
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
    Err(error) => {
      return Err(error).fs_context("failed to inspect Android manifest source script", &script);
    }
  };

  let mut temporary = tempfile::NamedTempFile::new_in(app_dir)
    .fs_context("failed to stage Android manifest source script", &script)?;
  temporary
    .write_all(MERGE_SCRIPT.as_bytes())
    .and_then(|()| match &permissions {
      Some(permissions) => temporary.as_file().set_permissions(permissions.clone()),
      None => Ok(()),
    })
    .and_then(|()| temporary.as_file().sync_all())
    .fs_context("failed to stage Android manifest source script", &script)?;
  let result = if permissions.is_some() {
    temporary.persist(&script)
  } else {
    temporary.persist_noclobber(&script)
  };
  result.with_context(|| {
    format!(
      "failed to install Android manifest source script {}",
      script.display()
    )
  })?;
  Ok(())
}

fn install_source_script(app_dir: &Path) -> Result<()> {
  install_merge_script(app_dir)?;

  let app_build = app_dir.join("build.gradle.kts");
  let app_build = dunce::canonicalize(&app_build)
    .fs_context("failed to resolve Android app build script", &app_build)?;
  let original = fs::read_to_string(&app_build)
    .fs_context("failed to read Android app build script", &app_build)?;
  // `android init` preserves the app's build script, including changes made by the user.
  if !original.lines().any(|line| line.trim() == APPLY_SCRIPT) {
    let newline = if original.contains("\r\n") {
      "\r\n"
    } else {
      "\n"
    };
    let mut updated = original;
    if !updated.ends_with('\n') {
      updated.push_str(newline);
    }
    updated.push_str(APPLY_SCRIPT);
    updated.push_str(newline);
    let permissions = fs::metadata(&app_build)
      .fs_context(
        "failed to read Android app build script permissions",
        &app_build,
      )?
      .permissions();
    let mut temporary = tempfile::NamedTempFile::new_in(app_build.parent().unwrap())
      .fs_context("failed to stage Android app build script", &app_build)?;
    temporary
      .write_all(updated.as_bytes())
      .and_then(|()| temporary.as_file().set_permissions(permissions))
      .and_then(|()| temporary.as_file().sync_all())
      .fs_context("failed to stage Android app build script", &app_build)?;
    temporary.persist(&app_build).with_context(|| {
      format!(
        "failed to replace Android app build script {}",
        app_build.display()
      )
    })?;
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  const NAMESPACE: &str = "com.example.app";

  #[test]
  fn absent_overlay_leaves_the_project_alone() {
    let tauri_dir = tempfile::tempdir().unwrap();
    let project_dir = tauri_dir.path().join("gen/android");
    prepare_manifest(tauri_dir.path(), &project_dir, NAMESPACE).unwrap();
    assert!(!project_dir.exists());
  }

  #[test]
  fn installs_the_source_script_once_and_preserves_existing_gradle_configuration() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let app_dir = tempfile::tempdir().unwrap();
    let app_build = app_dir.path().join("build.gradle.kts");
    let original = "android {\r\n    namespace = \"com.example.app\"\r\n}";
    fs::write(&app_build, original).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&app_build, fs::Permissions::from_mode(0o640)).unwrap();

    install_source_script(app_dir.path()).unwrap();
    install_source_script(app_dir.path()).unwrap();

    assert_eq!(
      fs::read_to_string(&app_build).unwrap(),
      format!("{original}\r\n{APPLY_SCRIPT}\r\n")
    );
    assert_eq!(
      fs::read_to_string(app_dir.path().join(SOURCE_SCRIPT)).unwrap(),
      MERGE_SCRIPT
    );
    #[cfg(unix)]
    assert_eq!(
      fs::metadata(app_build).unwrap().permissions().mode() & 0o777,
      0o640
    );
  }

  #[test]
  fn preserves_an_existing_user_script() {
    let app_dir = tempfile::tempdir().unwrap();
    let script = app_dir.path().join(SOURCE_SCRIPT);
    let app_build = app_dir.path().join("build.gradle.kts");
    let user_script = "tasks.register('customManifestTask')\n";
    fs::write(&script, user_script).unwrap();
    fs::write(&app_build, "").unwrap();

    let error = install_source_script(app_dir.path()).unwrap_err();
    assert!(error.to_string().contains("is already in use"));
    assert_eq!(fs::read_to_string(script).unwrap(), user_script);
    assert_eq!(fs::read_to_string(app_build).unwrap(), "");
  }

  #[test]
  #[cfg(unix)]
  fn refuses_to_follow_a_source_script_symlink() {
    let app_dir = tempfile::tempdir().unwrap();
    let script = app_dir.path().join(SOURCE_SCRIPT);
    let target = app_dir.path().join("custom.gradle");
    let previous = format!("{MERGE_SCRIPT}\n// Previous script version\n");
    fs::write(&target, &previous).unwrap();
    std::os::unix::fs::symlink(&target, &script).unwrap();

    let error = install_source_script(app_dir.path()).unwrap_err();
    assert!(error.to_string().contains("is already in use"));
    assert_eq!(fs::read_link(script).unwrap(), target);
    assert_eq!(fs::read_to_string(target).unwrap(), previous);
  }

  #[test]
  fn replaces_a_previous_generated_script_without_rewriting_it() {
    let app_dir = tempfile::tempdir().unwrap();
    let script = app_dir.path().join(SOURCE_SCRIPT);
    let previous_link = app_dir.path().join("previous.gradle");
    let previous = format!("{MERGE_SCRIPT}\n// Previous script version\n");
    fs::write(&script, &previous).unwrap();
    fs::hard_link(&script, &previous_link).unwrap();

    install_merge_script(app_dir.path()).unwrap();
    assert_eq!(fs::read_to_string(script).unwrap(), MERGE_SCRIPT);
    assert_eq!(fs::read_to_string(previous_link).unwrap(), previous);
  }

  fn write_gradle_wrapper(project_dir: &Path) {
    fs::create_dir_all(project_dir.join("gradle/wrapper")).unwrap();
    const ANDROID_TEMPLATE: include_dir::Dir<'_> =
      include_dir::include_dir!("$CARGO_MANIFEST_DIR/templates/mobile/android");
    for name in [
      "gradlew",
      "gradlew.bat",
      "gradle/wrapper/gradle-wrapper.properties",
      "gradle/wrapper/gradle-wrapper.jar",
    ] {
      fs::write(
        project_dir.join(name),
        ANDROID_TEMPLATE.get_file(name).unwrap().contents(),
      )
      .unwrap();
    }
  }

  #[test]
  #[ignore = "requires Java and the Android manifest merger dependencies"]
  fn prepares_android_manifest_with_gradle() {
    let tauri_dir = tempfile::tempdir().unwrap();
    let project_dir = tauri_dir.path().join("gen/android");
    let base = project_dir.join("app/src/main/AndroidManifest.xml");
    let overlay = tauri_dir.path().join(MANIFEST);
    let output = project_dir.join(".gradle/tauri/AndroidManifest.xml");
    fs::create_dir_all(base.parent().unwrap()).unwrap();
    write_gradle_wrapper(&project_dir);

    let base_xml = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">
  <uses-permission android:name="android.permission.INTERNET" />
  <application android:label="@string/app_name" android:usesCleartextTraffic="${usesCleartextTraffic}">
    <activity android:name=".MainActivity" android:exported="true">
      <intent-filter><action android:name="android.intent.action.MAIN" /></intent-filter>
    </activity>
    <service android:name=".SyncService" android:exported="false">
      <meta-data android:name="old_metadata" android:value="old" />
    </service>
  </application>
</manifest>"#;
    let overlay_xml = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    xmlns:tools="http://schemas.android.com/tools">
  <uses-permission android:name="android.permission.CAMERA" />
  <application android:label="Custom label" tools:replace="android:label">
    <activity android:name=".MainActivity">
      <intent-filter>
        <action android:name="android.intent.action.SEND" />
        <category android:name="android.intent.category.DEFAULT" />
        <data android:mimeType="text/plain" />
      </intent-filter>
    </activity>
    <service android:name=".SyncService" android:exported="false" tools:node="replace" />
  </application>
</manifest>"#;
    fs::write(&base, base_xml).unwrap();
    fs::write(&overlay, overlay_xml).unwrap();
    fs::write(project_dir.join("app/build.gradle.kts"), "").unwrap();
    let prepare = || prepare_manifest(tauri_dir.path(), &project_dir, NAMESPACE);

    prepare().unwrap();
    let merged = fs::read_to_string(&output).unwrap();
    assert_eq!(merged.matches(".MainActivity\"").count(), 1);
    assert!(merged.contains("android.intent.action.MAIN"));
    assert!(merged.contains("android.intent.action.SEND"));
    assert!(merged.contains("android.permission.INTERNET"));
    assert!(merged.contains("android.permission.CAMERA"));
    assert!(merged.contains("android:label=\"Custom label\""));
    assert!(merged.contains("${usesCleartextTraffic}"));
    assert!(merged.contains("tools:node=\"replace\""));
    assert!(!merged.contains("old_metadata"));
    assert!(!merged.contains("package="));
    assert_eq!(fs::read_to_string(&base).unwrap(), base_xml);

    prepare().unwrap();
    assert_eq!(fs::read_to_string(&output).unwrap(), merged);
    fs::write(&overlay, overlay_xml.replace("CAMERA", "VIBRATE")).unwrap();
    prepare().unwrap();
    let updated = fs::read_to_string(&output).unwrap();
    assert!(updated.contains("android.permission.VIBRATE"));
    assert!(!updated.contains("android.permission.CAMERA"));

    fs::write(&overlay, "<manifest").unwrap();
    assert!(prepare().is_err());
    assert_eq!(fs::read_to_string(&output).unwrap(), updated);

    fs::remove_file(overlay).unwrap();
    prepare().unwrap();
    assert!(!output.exists());
    assert_eq!(fs::read_to_string(base).unwrap(), base_xml);
  }
  #[test]
  #[ignore = "requires Java, Android SDK 36 and Android Gradle plugin dependencies"]
  fn packages_file_associations_added_during_the_rust_build() {
    let tauri_dir = tempfile::tempdir().unwrap();
    let project_dir = tauri_dir.path().join("gen/android");
    let app_dir = project_dir.join("app");
    let base = app_dir.join("src/main/AndroidManifest.xml");
    fs::create_dir_all(base.parent().unwrap()).unwrap();
    write_gradle_wrapper(&project_dir);
    fs::write(
      &base,
      r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">
  <application>
    <activity android:name=".MainActivity" android:exported="true">
    </activity>
  </application>
</manifest>"#,
    )
    .unwrap();
    fs::write(
      tauri_dir.path().join(MANIFEST),
      r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">
  <uses-permission android:name="android.permission.CAMERA" />
</manifest>"#,
    )
    .unwrap();

    // Run the real Tauri build script in the Rust task without cross-compiling an app.
    let cli_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tauri_build = tauri_utils::display_path(cli_dir.join("../tauri-build"));
    fs::write(
      tauri_dir.path().join("Cargo.toml"),
      format!(
        r#"[package]
name = "tauri-manifest-test"
version = "0.0.0"
edition = "2024"

[lib]
path = "lib.rs"

[build-dependencies]
tauri-build = {{ path = {tauri_build:?} }}

[workspace]
"#
      ),
    )
    .unwrap();
    fs::copy(
      cli_dir.join("../../Cargo.lock"),
      tauri_dir.path().join("Cargo.lock"),
    )
    .unwrap();
    #[cfg(windows)]
    {
      let icons = tauri_dir.path().join("icons");
      fs::create_dir(&icons).unwrap();
      fs::copy(
        cli_dir.join("templates/app/src-tauri/icons/icon.ico"),
        icons.join("icon.ico"),
      )
      .unwrap();
    }
    fs::write(tauri_dir.path().join("lib.rs"), "").unwrap();
    fs::write(
      tauri_dir.path().join("build.rs"),
      "fn main() { tauri_build::build(); }",
    )
    .unwrap();

    fs::write(project_dir.join("settings.gradle"), "include ':app'\n").unwrap();
    fs::write(
      project_dir.join("build.gradle"),
      r#"buildscript {
    repositories { google(); mavenCentral() }
    dependencies { classpath 'com.android.tools.build:gradle:9.5.2' }
}
allprojects { repositories { google(); mavenCentral() } }
"#,
    )
    .unwrap();
    let app_build = app_dir.join("build.gradle.kts");
    fs::write(
      &app_build,
      r#"plugins { id("com.android.application") }
android {
    namespace = "com.example.app"
    compileSdk = 36
}
tasks.register<Exec>("rustBuildDebug") {
    group = "rust"
    workingDir(rootProject.file("../.."))
    environment("TAURI_ANDROID_PROJECT_PATH", rootProject.projectDir)
    environment("DEP_TAURI_DEV", "true")
    commandLine(providers.environmentVariable("CARGO").getOrElse("cargo"), "check", "--quiet")
}
tasks.register("packageManifestTest") {
    dependsOn("processDebugManifestForPackage", "rustBuildDebug")
}
"#,
    )
    .unwrap();

    let write_config = |extension: &str, mime: &str| {
      fs::write(
        tauri_dir.path().join("tauri.conf.json"),
        serde_json::json!({
          "identifier": NAMESPACE,
          "bundle": { "fileAssociations": [{ "ext": [extension], "mimeType": mime }] },
        })
        .to_string(),
      )
      .unwrap();
    };
    let package_manifest = || {
      let result = gradle(&project_dir, &project_dir)
        .args([
          "--quiet",
          "--configuration-cache",
          ":app:packageManifestTest",
        ])
        .output()
        .unwrap();
      assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
      );
      fs::read_to_string(app_dir.join(
        "build/intermediates/packaged_manifests/debug/processDebugManifestForPackage/AndroidManifest.xml",
      ))
      .unwrap()
    };

    write_config("pdf", "application/pdf");
    prepare_manifest(tauri_dir.path(), &project_dir, NAMESPACE).unwrap();
    fs::remove_dir_all(project_dir.join(".gradle/tauri")).unwrap();
    let packaged = package_manifest();
    assert!(packaged.contains("android.permission.CAMERA"));
    assert!(packaged.contains("android.intent.action.VIEW"));
    assert!(packaged.contains("application/pdf"));

    write_config("png", "image/png");
    let packaged = package_manifest();
    assert!(packaged.contains("android.permission.CAMERA"));
    assert!(packaged.contains("image/png"));
    assert!(!packaged.contains("application/pdf"));

    // Gradle checks the configured source after evaluating the entire DSL.
    let mut build = fs::OpenOptions::new().append(true).open(app_build).unwrap();
    writeln!(
      build,
      r#"android.sourceSets.getByName("main").manifest.srcFile("custom.xml")"#
    )
    .unwrap();
    let result = gradle(&project_dir, &project_dir)
      .args(["--quiet", ":app:tasks"])
      .output()
      .unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
      error.contains("require the default Gradle main manifest"),
      "{error}"
    );
    assert!(error.contains("custom.xml"), "{error}");
  }
}
