// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{
  fs,
  path::PathBuf,
  process::{Command, Output},
};

use tauri_utils::acl::capability::{Capability, CapabilityFile};

struct Project {
  dir: tempfile::TempDir,
  file: &'static str,
}

impl Project {
  /// A Tauri project whose only capability file is `file`.
  fn new(file: &'static str, content: &str) -> Self {
    let dir = tempfile::tempdir().unwrap();
    let tauri_dir = dir.path().join("src-tauri");
    fs::create_dir_all(tauri_dir.join("capabilities")).unwrap();
    fs::write(
      tauri_dir.join("tauri.conf.json"),
      r#"{ "identifier": "com.tauri.test" }"#,
    )
    .unwrap();
    let project = Self { dir, file };
    fs::write(project.path(), content).unwrap();
    project
  }

  fn capabilities_dir(&self) -> PathBuf {
    self.dir.path().join("src-tauri/capabilities")
  }

  fn path(&self) -> PathBuf {
    self.capabilities_dir().join(self.file)
  }

  fn permission(&self, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cargo-tauri"))
      .args(["tauri", "permission"])
      .args(args)
      .current_dir(self.dir.path())
      .output()
      .expect("failed to run cargo-tauri permission")
  }

  fn content(&self) -> String {
    fs::read_to_string(self.path()).unwrap()
  }

  /// The permissions of each capability, as the build sees them.
  fn permissions(&self) -> Vec<Vec<String>> {
    let capabilities: Vec<Capability> = match CapabilityFile::load(self.path()).unwrap() {
      CapabilityFile::Capability(capability) => vec![capability],
      CapabilityFile::List(capabilities) | CapabilityFile::NamedList { capabilities } => {
        capabilities
      }
    };
    capabilities
      .iter()
      .map(|c| {
        c.permissions
          .iter()
          .map(|p| p.identifier().get().to_string())
          .collect()
      })
      .collect()
  }
}

/// Two capabilities in every format that can hold more than one.
const LISTS: [(&str, &str); 4] = [
  (
    "named.json",
    r#"{ "capabilities": [
      { "identifier": "first", "windows": ["main"], "permissions": ["core:default", "fs:default"] },
      { "identifier": "second", "windows": ["other"], "permissions": ["os:default", { "identifier": "fs:allow-read", "allow": [{ "path": "$HOME" }] }] }
    ] }"#,
  ),
  (
    "array.json",
    r#"[
      { "identifier": "first", "windows": ["main"], "permissions": ["core:default", "fs:default"] },
      { "identifier": "second", "windows": ["other"], "permissions": ["os:default", { "identifier": "fs:allow-read", "allow": [{ "path": "$HOME" }] }] }
    ]"#,
  ),
  (
    "tables.toml",
    r#"# file comment
[[capabilities]]
identifier = "first" # first comment
windows = ["main"]
permissions = ["core:default", "fs:default"]

# second comment
[[capabilities]]
identifier = "second"
windows = ["other"]
permissions = ["os:default", { identifier = "fs:allow-read", allow = [{ path = "$HOME" }] }]
"#,
  ),
  (
    "inline.toml",
    r#"# file comment
capabilities = [
  # first comment
  { identifier = "first", windows = ["main"], permissions = ["core:default", "fs:default"] },
  # second comment
  { identifier = "second", windows = ["other"], permissions = ["os:default", { identifier = "fs:allow-read", allow = [{ path = "$HOME" }] }] },
]
"#,
  ),
];

#[test]
fn add_updates_only_the_requested_capability_of_a_list() {
  for (file, content) in LISTS {
    let project = Project::new(file, content);
    let output = project.permission(&["add", "dialog:default", "second"]);
    assert!(output.status.success(), "{file}: {output:?}");
    assert_eq!(
      project.permissions(),
      [
        vec!["core:default", "fs:default"],
        vec!["os:default", "fs:allow-read", "dialog:default"]
      ],
      "{file}"
    );
    if file.ends_with(".toml") {
      // nothing but the new permission changed
      assert_eq!(
        project.content().replace(", \"dialog:default\"", ""),
        content,
        "{file}"
      );
    }
  }
}

#[test]
fn add_without_a_capability_name_updates_a_list_of_one() {
  for (file, content) in [
    (
      "named.json",
      r#"{ "capabilities": [{ "identifier": "main", "permissions": [] }] }"#,
    ),
    (
      "array.json",
      r#"[{ "identifier": "main", "permissions": [] }]"#,
    ),
    (
      "tables.toml",
      "[[capabilities]]\nidentifier = \"main\"\npermissions = []\n",
    ),
    (
      "inline.toml",
      "capabilities = [{ identifier = \"main\", permissions = [] }]\n",
    ),
  ] {
    let project = Project::new(file, content);
    let output = project.permission(&["add", "fs:default"]);
    assert!(output.status.success(), "{file}: {output:?}");
    assert_eq!(project.permissions(), [["fs:default"]], "{file}");

    // adding it again changes nothing
    let content = project.content();
    let output = project.permission(&["add", "fs:default"]);
    assert!(output.status.success(), "{file}: {output:?}");
    assert_eq!(project.content(), content, "{file}");
  }
}

#[test]
fn add_picks_the_capability_of_a_list_that_matches_the_plugin_platforms() {
  let project = Project::new(
    "all.json",
    r#"[
      { "identifier": "main", "permissions": [] },
      { "identifier": "desktop-capability", "platforms": ["macOS", "windows", "linux"], "permissions": [] }
    ]"#,
  );
  let output = project.permission(&["add", "global-shortcut:default"]);
  assert!(output.status.success(), "{output:?}");
  assert_eq!(
    project.permissions(),
    [vec![], vec!["global-shortcut:default"]]
  );
  assert!(!project.capabilities_dir().join("desktop.json").exists());
}

#[test]
fn add_does_not_reuse_an_identifier_from_a_list() {
  let project = Project::new(
    "all.json",
    r#"[{ "identifier": "desktop-capability", "permissions": [] }]"#,
  );
  let output = project.permission(&["add", "global-shortcut:default"]);
  assert!(output.status.success(), "{output:?}");
  let created = fs::read_to_string(project.capabilities_dir().join("desktop-2.json")).unwrap();
  assert!(created.contains("desktop-capability-2"), "{created}");
}

#[test]
fn add_fails_when_there_is_nothing_to_update() {
  for (file, content) in [
    ("named.json", r#"{ "capabilities": [] }"#),
    ("array.json", "[]"),
    ("inline.toml", "capabilities = []\n"),
    // the build rejects capabilities without an identifier
    ("no-id.json", r#"[{ "permissions": [] }]"#),
    ("no-id.toml", "[[capabilities]]\npermissions = []\n"),
    // `permissions` is not something the permission can be added to
    (
      "invalid.json",
      r#"[{ "identifier": "main", "permissions": "fs:default" }]"#,
    ),
  ] {
    let project = Project::new(file, content);
    let output = project.permission(&["add", "fs:default"]);
    assert!(!output.status.success(), "{file}: {output:?}");
    assert_eq!(project.content(), content, "{file}");
  }
}

#[test]
fn rm_updates_every_capability_of_a_list() {
  for (file, content) in LISTS {
    let project = Project::new(file, content);
    let output = project.permission(&["rm", "fs:*"]);
    assert!(output.status.success(), "{file}: {output:?}");
    assert_eq!(
      project.permissions(),
      [["core:default"], ["os:default"]],
      "{file}"
    );
    if file.ends_with(".toml") {
      for comment in ["# file comment", "# first comment", "# second comment"] {
        assert!(project.content().contains(comment), "{file}: {comment}");
      }
    }
  }
}

#[test]
fn rm_leaves_a_file_without_the_permission_alone() {
  for (file, content) in LISTS
    .into_iter()
    .chain([("empty.json", "[]"), ("empty.toml", "capabilities = []\n")])
  {
    let project = Project::new(file, content);
    let output = project.permission(&["rm", "dialog:*"]);
    assert!(output.status.success(), "{file}: {output:?}");
    assert_eq!(project.content(), content, "{file}");
  }
}

/// A list whose capabilities apply to remote URLs or to nothing at all.
const REMOTE_AND_DISABLED: &str = r#"[
  { "identifier": "desktop-capability", "platforms": ["macOS"], "local": false, "remote": { "urls": ["https://tauri.app"] }, "permissions": [] },
  { "identifier": "local-and-remote", "platforms": ["macOS"], "remote": { "urls": ["https://tauri.app"] }, "permissions": [] },
  { "identifier": "neither", "platforms": ["macOS"], "local": false, "permissions": [] },
  { "identifier": "disabled", "platforms": [], "permissions": [] }
]"#;

#[test]
fn add_only_uses_remote_or_disabled_capabilities_of_a_list_by_name() {
  let project = Project::new("all.json", REMOTE_AND_DISABLED);
  let output = project.permission(&["add", "fs:default"]);
  assert!(!output.status.success(), "{output:?}");
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert!(
    stderr.contains("tauri permission add fs:default <CAPABILITY>"),
    "{stderr}"
  );
  assert_eq!(project.content(), REMOTE_AND_DISABLED);

  for name in [
    "desktop-capability",
    "local-and-remote",
    "neither",
    "disabled",
  ] {
    let output = project.permission(&["add", "fs:default", name]);
    assert!(output.status.success(), "{output:?}");
  }
  assert_eq!(project.permissions(), [["fs:default"]; 4]);
}

#[test]
fn add_creates_a_capability_instead_of_using_remote_or_disabled_ones_of_a_list() {
  let project = Project::new("all.json", REMOTE_AND_DISABLED);
  let output = project.permission(&["add", "global-shortcut:default"]);
  assert!(output.status.success(), "{output:?}");
  assert_eq!(project.content(), REMOTE_AND_DISABLED);
  // the identifier of the remote capability is not reused
  let created = fs::read_to_string(project.capabilities_dir().join("desktop-2.json")).unwrap();
  assert!(created.contains("desktop-capability-2"), "{created}");
}

#[test]
fn add_picks_the_only_capability_of_a_list_without_remote_urls() {
  let project = Project::new(
    "all.toml",
    r#"[[capabilities]]
identifier = "remote"
remote = { urls = ["https://tauri.app"] }
permissions = []

[[capabilities]]
identifier = "main"
permissions = []
"#,
  );
  let output = project.permission(&["add", "fs:default"]);
  assert!(output.status.success(), "{output:?}");
  assert_eq!(project.permissions(), [vec![], vec!["fs:default"]]);
}

#[test]
fn permissions_written_as_toml_tables() {
  for (file, content, added) in [
    (
      "single.toml",
      r#"identifier = "main"

# scoped
[[permissions]]
identifier = "fs:allow-read"
allow = [{ path = "$HOME" }]
"#,
      r#"identifier = "main"

# scoped
[[permissions]]
identifier = "fs:allow-read"
allow = [{ path = "$HOME" }]

[[permissions]]
identifier = "os:default"
"#,
    ),
    (
      "list.toml",
      r#"[[capabilities]]
identifier = "main"

# scoped
[[capabilities.permissions]]
identifier = "fs:allow-read"
allow = [{ path = "$HOME" }]

# other
[[capabilities]]
identifier = "other"
permissions = []
"#,
      r#"[[capabilities]]
identifier = "main"

# scoped
[[capabilities.permissions]]
identifier = "fs:allow-read"
allow = [{ path = "$HOME" }]

[[capabilities.permissions]]
identifier = "os:default"

# other
[[capabilities]]
identifier = "other"
permissions = []
"#,
    ),
  ] {
    let project = Project::new(file, content);
    assert_eq!(project.permissions()[0], ["fs:allow-read"], "{file}");

    // adding it twice adds it once
    for _ in 0..2 {
      let output = project.permission(&["add", "os:default", "main"]);
      assert!(output.status.success(), "{file}: {output:?}");
      assert_eq!(project.content(), added, "{file}");
    }

    let output = project.permission(&["rm", "fs:*"]);
    assert!(output.status.success(), "{file}: {output:?}");
    assert_eq!(project.permissions()[0], ["os:default"], "{file}");

    // the build requires `permissions` even when nothing is left in it
    let output = project.permission(&["rm", "os:*"]);
    assert!(output.status.success(), "{file}: {output:?}");
    assert!(project.permissions()[0].is_empty(), "{file}");
    assert!(project.content().contains("permissions = []\n"), "{file}");
  }
}

#[test]
fn single_capability_files_still_work() {
  for (file, content) in [
    (
      "main.json",
      r#"{ "identifier": "main", "permissions": ["core:default"] }"#,
    ),
    (
      "main.toml",
      "identifier = \"main\" # comment\npermissions = [\"core:default\"]\n",
    ),
  ] {
    let project = Project::new(file, content);
    let output = project.permission(&["add", "fs:default"]);
    assert!(output.status.success(), "{file}: {output:?}");
    assert_eq!(project.permissions(), [["core:default", "fs:default"]]);
    let output = project.permission(&["rm", "fs:*"]);
    assert!(output.status.success(), "{file}: {output:?}");
    assert_eq!(project.permissions(), [["core:default"]]);
    if file.ends_with(".toml") {
      assert_eq!(project.content(), content);
    }
  }
}
