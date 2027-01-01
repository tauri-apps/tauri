// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

#![cfg(target_os = "linux")]

use tauri_bundler::{
  BundleBinary, BundleSettings, PackageSettings, PackageType, SettingsBuilder, bundle_project,
};

#[test]
fn deb_filename_uses_package_name() {
  let out = tempfile::tempdir().unwrap();
  std::fs::write(out.path().join("my-app"), b"test binary").unwrap();
  let settings = SettingsBuilder::new()
    .project_out_directory(out.path())
    .package_types(vec![PackageType::Deb])
    .target("x86_64-unknown-linux-gnu".into())
    .binary_patching(false)
    .binaries(vec![BundleBinary::new("my-app".into(), true)])
    .package_settings(PackageSettings {
      product_name: "My App".into(),
      version: "1.2.3".into(),
      description: "Test application".into(),
      homepage: None,
      authors: None,
      default_run: None,
    })
    .bundle_settings(BundleSettings {
      identifier: Some("com.example.myapp".into()),
      ..Default::default()
    })
    .build()
    .unwrap();

  let bundles = bundle_project(&settings).unwrap();
  let path = &bundles[0].bundle_paths[0];
  assert!(path.is_file());
  assert_eq!(path.file_name().unwrap(), "my-app_1.2.3_amd64.deb");
}
