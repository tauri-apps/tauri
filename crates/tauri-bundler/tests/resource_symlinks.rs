// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

#![cfg(unix)]

use std::{fs, os::unix::fs::symlink, path::Path};
use tauri_bundler::{BundleSettings, PackageSettings, SettingsBuilder};

fn with_glob(root: &Path) {
  stage(root, vec![format!("{}/resources/**/*", root.display())]);
}

fn stage(root: &Path, resources: Vec<String>) {
  let output = root.join("app/Contents/Resources");
  let settings = SettingsBuilder::new()
    .target("aarch64-apple-darwin".into())
    .project_out_directory(&output)
    .package_settings(PackageSettings {
      product_name: "fixture".into(),
      version: "0.1.0".into(),
      description: String::new(),
      homepage: None,
      authors: None,
      default_run: None,
    })
    .bundle_settings(BundleSettings {
      resources: Some(resources),
      ..Default::default()
    })
    .build()
    .unwrap();
  settings.copy_resources(&output).unwrap();
}

#[test]
fn reporter_relative_file_link() {
  let tmp = tempfile::tempdir_in(".").unwrap();
  let root = tmp.path();
  let lib = root.join("resources/lib/load/bin");
  let bin = root.join("resources/bin");
  fs::create_dir_all(&lib).unwrap();
  fs::create_dir_all(&bin).unwrap();
  fs::write(lib.join("hash.js"), b"expected payload").unwrap();
  symlink("../lib/load/bin/hash.js", bin.join("hash")).unwrap();
  with_glob(root);

  let staged = root
    .join("app/Contents/Resources")
    .join(tauri_utils::resources::resource_relpath(root))
    .join("resources/bin/hash");
  assert!(
    staged.exists(),
    "staged file missing at {}",
    staged.display()
  );
  assert_eq!(
    fs::read_link(&staged).unwrap(),
    Path::new("../lib/load/bin/hash.js")
  );
  assert_eq!(fs::read(&staged).unwrap(), b"expected payload");
}

#[test]
fn globbed_framework_keeps_directory_links() {
  let tmp = tempfile::tempdir_in(".").unwrap();
  let root = tmp.path();
  let framework = root.join("resources/Fake.framework");
  fs::create_dir_all(framework.join("Versions/A/Resources")).unwrap();
  fs::write(framework.join("Versions/A/Fake"), b"executable").unwrap();
  fs::write(framework.join("Versions/A/Resources/sample"), b"resource").unwrap();
  symlink("A", framework.join("Versions/Current")).unwrap();
  symlink("Versions/Current/Fake", framework.join("Fake")).unwrap();
  symlink("Versions/Current/Resources", framework.join("Resources")).unwrap();
  with_glob(root);

  let staged = root
    .join("app/Contents/Resources")
    .join(tauri_utils::resources::resource_relpath(root))
    .join("resources/Fake.framework");
  let mut invalid = Vec::new();
  for (entry, target) in [
    ("Versions/Current", "A"),
    ("Resources", "Versions/Current/Resources"),
    ("Fake", "Versions/Current/Fake"),
  ] {
    let path = staged.join(entry);
    println!(
      "{entry}: present={} symlink={} directory={}",
      path.exists(),
      path.is_symlink(),
      path.is_dir()
    );
    if fs::read_link(path).ok().as_deref() != Some(Path::new(target)) {
      invalid.push(entry);
    }
  }
  assert!(invalid.is_empty(), "incorrect link entries: {invalid:?}");
}

#[test]
fn lone_directory_link_gets_a_parent() {
  let tmp = tempfile::tempdir_in(".").unwrap();
  let root = tmp.path();
  let resources = root.join("resources");
  fs::create_dir_all(resources.join("real")).unwrap();
  fs::create_dir_all(resources.join("aliases")).unwrap();
  fs::write(resources.join("real/file"), b"payload").unwrap();
  symlink("../real", resources.join("aliases/current")).unwrap();
  stage(root, vec![resources.to_string_lossy().into_owned()]);
  let out = root
    .join("app/Contents/Resources")
    .join(tauri_utils::resources::resource_relpath(&resources));
  assert_eq!(
    fs::read_link(out.join("aliases/current")).unwrap(),
    Path::new("../real")
  );
  assert_eq!(
    fs::read(out.join("aliases/current/file")).unwrap(),
    b"payload"
  );
}

#[test]
fn selected_file_is_not_discarded_when_link_cannot_be_preserved() {
  let tmp = tempfile::tempdir_in(".").unwrap();
  let root = tmp.path();
  let resources = root.join("resources");
  fs::create_dir_all(resources.join("real")).unwrap();
  fs::create_dir_all(resources.join("aliases")).unwrap();
  fs::write(resources.join("real/file"), b"payload").unwrap();
  fs::write(resources.join("real/shared"), b"shared").unwrap();
  symlink("../real", resources.join("aliases/current")).unwrap();
  stage(
    root,
    vec![
      format!("{}/aliases/*", resources.display()),
      format!("{}/aliases/current/file", resources.display()),
      format!("{}/aliases/current/shared", resources.display()),
      format!("{}/real/shared", resources.display()),
    ],
  );
  let out = root
    .join("app/Contents/Resources")
    .join(tauri_utils::resources::resource_relpath(&resources));
  assert!(!out.join("aliases/current").is_symlink());
  assert_eq!(
    fs::read(out.join("aliases/current/file")).unwrap(),
    b"payload"
  );
  assert_eq!(
    fs::read(out.join("aliases/current/shared")).unwrap(),
    b"shared"
  );
  assert_eq!(fs::read(out.join("real/shared")).unwrap(), b"shared");
  assert!(!out.join("real/file").exists());
}

#[test]
fn preserved_directory_link_keeps_explicitly_selected_nested_file() {
  let tmp = tempfile::tempdir_in(".").unwrap();
  let root = tmp.path();
  let resources = root.join("resources");
  fs::create_dir_all(resources.join("real")).unwrap();
  fs::create_dir_all(resources.join("nested")).unwrap();
  fs::write(resources.join("real/marker"), b"marker").unwrap();
  fs::write(resources.join("nested/file"), b"payload").unwrap();
  symlink("real", resources.join("alias")).unwrap();
  symlink("../nested", resources.join("real/inner")).unwrap();

  stage(
    root,
    [
      "ali*",
      "real/marker",
      "nested/file",
      "alias/marker",
      "alias/inner/file",
    ]
    .map(|entry| resources.join(entry).to_string_lossy().into_owned())
    .to_vec(),
  );

  let out = root
    .join("app/Contents/Resources")
    .join(tauri_utils::resources::resource_relpath(&resources));
  assert_eq!(fs::read_link(out.join("alias")).unwrap(), Path::new("real"));
  assert_eq!(fs::read(out.join("alias/marker")).unwrap(), b"marker");
  assert_eq!(fs::read(out.join("alias/inner/file")).unwrap(), b"payload");
  assert_eq!(fs::read(out.join("nested/file")).unwrap(), b"payload");
}

#[test]
fn link_to_target_selected_through_directory_alias_is_preserved() {
  let tmp = tempfile::tempdir().unwrap();
  let root = tmp.path().canonicalize().unwrap();
  let resources = root.join("resources");
  fs::create_dir_all(resources.join("real")).unwrap();
  fs::write(resources.join("real/file"), b"payload").unwrap();
  symlink("real", resources.join("alias")).unwrap();
  symlink("alias/file", resources.join("link")).unwrap();

  stage(
    &root,
    ["alias/file", "link"]
      .map(|entry| resources.join(entry).to_string_lossy().into_owned())
      .to_vec(),
  );

  let out = root
    .join("app/Contents/Resources")
    .join(tauri_utils::resources::resource_relpath(&resources));
  assert_eq!(
    fs::read_link(out.join("link")).unwrap(),
    Path::new("alias/file")
  );
  assert_eq!(fs::read(out.join("link")).unwrap(), b"payload");
  assert!(!out.join("real").exists());
}

#[test]
fn restaging_updates_a_link_without_overwriting_its_old_target() {
  let tmp = tempfile::tempdir().unwrap();
  let root = tmp.path().canonicalize().unwrap();
  let resources = root.join("resources");
  fs::create_dir_all(&resources).unwrap();
  for (name, bytes) in [
    ("first", b"first"),
    ("second", b"other"),
    ("unselected", b"third"),
  ] {
    fs::write(resources.join(name), bytes).unwrap();
  }
  let source_link = resources.join("link");
  symlink("first", &source_link).unwrap();
  let patterns = || {
    ["first", "second", "link"]
      .map(|entry| resources.join(entry).to_string_lossy().into_owned())
      .to_vec()
  };
  let out = root
    .join("app/Contents/Resources")
    .join(tauri_utils::resources::resource_relpath(&resources));
  stage(&root, patterns());
  assert_eq!(fs::read_link(out.join("link")).unwrap(), Path::new("first"));

  fs::remove_file(&source_link).unwrap();
  symlink("second", &source_link).unwrap();
  stage(&root, patterns());
  assert_eq!(
    fs::read_link(out.join("link")).unwrap(),
    Path::new("second")
  );

  fs::remove_file(&source_link).unwrap();
  symlink("unselected", &source_link).unwrap();
  stage(&root, patterns());
  assert!(!out.join("link").is_symlink());
  assert_eq!(fs::read(out.join("link")).unwrap(), b"third");
  assert_eq!(fs::read(out.join("first")).unwrap(), b"first");
  assert_eq!(fs::read(out.join("second")).unwrap(), b"other");
  assert!(!out.join("unselected").exists());
}

#[test]
fn absolute_file_link_is_copied_even_when_its_target_is_selected() {
  let tmp = tempfile::tempdir().unwrap();
  let root = tmp.path().canonicalize().unwrap();
  let resources = root.join("resources");
  fs::create_dir(&resources).unwrap();
  fs::write(resources.join("file"), b"payload").unwrap();
  symlink(resources.join("file"), resources.join("alias")).unwrap();

  with_glob(&root);

  let out = root
    .join("app/Contents/Resources")
    .join(tauri_utils::resources::resource_relpath(&resources));
  assert!(!out.join("alias").is_symlink());
  assert_eq!(fs::read(out.join("alias")).unwrap(), b"payload");
  assert_eq!(fs::read(out.join("file")).unwrap(), b"payload");
}

#[test]
fn restaging_does_not_preserve_a_link_to_a_previously_selected_target() {
  let tmp = tempfile::tempdir().unwrap();
  let root = tmp.path().canonicalize().unwrap();
  let resources = root.join("resources");
  fs::create_dir(&resources).unwrap();
  let source = resources.join("file");
  let alias = resources.join("alias");
  fs::write(&source, b"old payload").unwrap();
  symlink("file", &alias).unwrap();
  with_glob(&root);

  let out = root
    .join("app/Contents/Resources")
    .join(tauri_utils::resources::resource_relpath(&resources));
  assert_eq!(fs::read_link(out.join("alias")).unwrap(), Path::new("file"));

  fs::write(&source, b"new payload").unwrap();
  stage(&root, vec![alias.to_str().unwrap().to_owned()]);

  assert!(!out.join("alias").is_symlink());
  assert_eq!(fs::read(out.join("alias")).unwrap(), b"new payload");
  assert_eq!(fs::read(out.join("file")).unwrap(), b"old payload");
}

#[test]
fn file_link_chain_preserves_links_to_selected_fallbacks() {
  for select_data in [false, true] {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let resources = root.join("resources");
    fs::create_dir(&resources).unwrap();
    fs::write(resources.join("data"), b"payload").unwrap();
    symlink("data", resources.join("first")).unwrap();
    symlink("first", resources.join("second")).unwrap();

    let mut selected = vec!["second", "first"];
    if select_data {
      selected.push("data");
    }
    stage(
      &root,
      selected
        .into_iter()
        .map(|entry| resources.join(entry).to_string_lossy().into_owned())
        .collect(),
    );

    let out = root
      .join("app/Contents/Resources")
      .join(tauri_utils::resources::resource_relpath(&resources));
    let first = out.join("first");
    if select_data {
      assert_eq!(fs::read_link(&first).unwrap(), Path::new("data"));
    } else {
      assert!(fs::symlink_metadata(&first).unwrap().is_file());
      assert!(!out.join("data").exists());
    }
    let second = out.join("second");
    assert_eq!(fs::read_link(&second).unwrap(), Path::new("first"));
    assert_eq!(fs::read(second).unwrap(), b"payload");
  }
}
