// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::path::{Path, PathBuf};

use clap::Parser;

use super::{json_capabilities_mut, toml_capabilities_mut};
use crate::{
  Result,
  error::{Context, ErrorExt},
  helpers::{app_paths::resolve_tauri_dir, prompts},
};

enum TomlOrJson {
  Toml(toml_edit::DocumentMut),
  Json(serde_json::Value),
}

/// A capability inside of a capability file.
enum CapabilityMut<'a> {
  Toml(&'a mut dyn toml_edit::TableLike),
  Json(&'a mut serde_json::Value),
}

impl CapabilityMut<'_> {
  fn identifier(&self) -> &str {
    match self {
      CapabilityMut::Toml(t) => t
        .get("identifier")
        .and_then(|k| k.as_str())
        .unwrap_or_default(),
      CapabilityMut::Json(j) => j
        .get("identifier")
        .and_then(|k| k.as_str())
        .unwrap_or_default(),
    }
  }

  fn platforms(&self) -> Option<Vec<&str>> {
    match self {
      CapabilityMut::Toml(t) => t.get("platforms").and_then(|k| {
        k.as_array()
          .and_then(|array| array.iter().map(|v| v.as_str()).collect())
      }),
      CapabilityMut::Json(j) => j.get("platforms").and_then(|k| {
        if let Some(array) = k.as_array() {
          let mut items = Vec::new();
          for item in array {
            if let Some(s) = item.as_str() {
              items.push(s);
            }
          }
          Some(items)
        } else {
          None
        }
      }),
    }
  }

  /// Whether the capability has an identifier and only applies to the local app, on some platform.
  fn is_local_only(&self) -> bool {
    let (local, remote) = match self {
      CapabilityMut::Toml(t) => (
        t.get("local").and_then(|l| l.as_bool()),
        t.contains_key("remote"),
      ),
      CapabilityMut::Json(j) => (
        j.get("local").and_then(|l| l.as_bool()),
        j.get("remote").is_some_and(|r| !r.is_null()),
      ),
    };
    !self.identifier().is_empty()
      && local != Some(false)
      && !remote
      && self
        .platforms()
        .is_none_or(|platforms| !platforms.is_empty())
  }

  /// Returns whether the permission was added.
  fn insert_permission(&mut self, identifier: String) -> bool {
    match self {
      CapabilityMut::Toml(t) => {
        let permissions = t.entry("permissions").or_insert_with(|| {
          toml_edit::Item::Value(toml_edit::Value::Array(toml_edit::Array::new()))
        });
        if let Some(permissions) = permissions.as_array_mut() {
          permissions.push(identifier);
          return true;
        }
        if let Some(permissions) = permissions.as_array_of_tables_mut() {
          let mut permission = toml_edit::Table::new();
          permission.insert("identifier", toml_edit::value(identifier));
          permissions.push(permission);
          return true;
        }
      }

      CapabilityMut::Json(j) => {
        if let Some(o) = j.as_object_mut() {
          let permissions = o
            .entry("permissions")
            .or_insert_with(|| serde_json::Value::Array(Vec::new()));
          if let Some(permissions) = permissions.as_array_mut() {
            permissions.push(serde_json::Value::String(identifier));
            return true;
          }
        }
      }
    }
    false
  }

  fn has_permission(&self, identifier: &str) -> bool {
    (|| {
      Some(match self {
        CapabilityMut::Toml(t) => match t.get("permissions")? {
          toml_edit::Item::ArrayOfTables(tables) => tables
            .iter()
            .any(|table| table.get("identifier").and_then(|i| i.as_str()) == Some(identifier)),
          permissions => permissions
            .as_array()?
            .iter()
            .any(|value| value.as_str() == Some(identifier)),
        },

        CapabilityMut::Json(j) => j
          .as_object()?
          .get("permissions")?
          .as_array()?
          .iter()
          .any(|value| value.as_str() == Some(identifier)),
      })
    })()
    .unwrap_or_default()
  }
}

impl TomlOrJson {
  fn is_list(&self) -> bool {
    match self {
      TomlOrJson::Toml(t) => t.contains_key("capabilities"),
      TomlOrJson::Json(j) => j.is_array() || j.get("capabilities").is_some(),
    }
  }

  fn capabilities_mut(&mut self) -> Vec<CapabilityMut<'_>> {
    match self {
      TomlOrJson::Toml(t) => toml_capabilities_mut(t)
        .into_iter()
        .map(CapabilityMut::Toml)
        .collect(),
      TomlOrJson::Json(j) => json_capabilities_mut(j)
        .into_iter()
        .map(CapabilityMut::Json)
        .collect(),
    }
  }

  fn to_string(&self) -> Result<String> {
    Ok(match self {
      TomlOrJson::Toml(t) => t.to_string(),
      TomlOrJson::Json(j) => {
        serde_json::to_string_pretty(&j).context("failed to serialize JSON")?
      }
    })
  }
}

fn capability_file_from_path<P: AsRef<Path>>(path: P) -> Option<TomlOrJson> {
  match path.as_ref().extension().and_then(|o| o.to_str()) {
    Some("toml") => std::fs::read_to_string(&path)
      .ok()
      .and_then(|c| c.parse::<toml_edit::DocumentMut>().ok())
      .map(TomlOrJson::Toml),
    Some("json") => std::fs::read(&path)
      .ok()
      .and_then(|c| serde_json::from_slice::<serde_json::Value>(&c).ok())
      .map(TomlOrJson::Json),
    _ => None,
  }
}

/// Finds an identifier and a file path for a new `target_name` capability
/// that do not collide with an existing capability, so no user file is overwritten.
fn new_capability_name(
  capabilities_dir: &Path,
  target_name: &str,
  existing_identifiers: &[String],
) -> (String, PathBuf) {
  (1..)
    .map(|n| {
      let suffix = if n == 1 {
        String::new()
      } else {
        format!("-{n}")
      };
      (
        format!("{target_name}-capability{suffix}"),
        capabilities_dir.join(format!("{target_name}{suffix}.json")),
      )
    })
    .find(|(identifier, path)| !path.exists() && !existing_identifiers.contains(identifier))
    .expect("unbounded iterator always finds a name")
}

#[derive(Debug, Parser)]
#[clap(about = "Add a permission to capabilities")]
pub struct Options {
  /// Permission to add.
  pub identifier: String,
  /// Capability to add the permission to.
  pub capability: Option<String>,
}

pub fn command(options: Options) -> Result<()> {
  let dir = match resolve_tauri_dir() {
    Some(t) => t,
    None => std::env::current_dir().context("failed to resolve current directory")?,
  };
  add_permission(options, &dir, |prompt, items| {
    prompts::multiselect(prompt, items, None)
  })
}

fn add_permission(
  options: Options,
  dir: &Path,
  select: impl FnOnce(&str, &[&str]) -> Result<Vec<usize>>,
) -> Result<()> {
  let capabilities_dir = dir.join("capabilities");
  if !capabilities_dir.exists() {
    crate::error::bail!(
      "Couldn't find capabilities directory at {}",
      dunce::simplified(&capabilities_dir).display()
    );
  }

  let known_plugins = crate::helpers::plugins::known_plugins();
  let known_plugin = options
    .identifier
    .split_once(':')
    .and_then(|(plugin, _permission)| known_plugins.get(&plugin));

  let mut files = std::fs::read_dir(&capabilities_dir)
    .fs_context(
      "failed to read capabilities directory",
      capabilities_dir.clone(),
    )?
    .flatten()
    .filter(|e| e.file_type().map(|e| e.is_file()).unwrap_or_default())
    .filter_map(|e| {
      let path = e.path();
      capability_file_from_path(&path).map(|file| (file, path))
    })
    .collect::<Vec<_>>();

  let existing_identifiers = files
    .iter_mut()
    .flat_map(|(file, _path)| file.capabilities_mut())
    .map(|capability| capability.identifier().to_string())
    .collect::<Vec<_>>();

  let named = options.capability.is_some();
  let capabilities_iter = files
    .iter_mut()
    .flat_map(|(file, path)| {
      let path = path.as_path();
      // the other capabilities of a list are only updated when asked for by name
      let any = named || !file.is_list();
      file
        .capabilities_mut()
        .into_iter()
        .filter(move |capability| any || capability.is_local_only())
        .map(move |capability| (capability, path))
    })
    .filter(|(capability, _path)| match &options.capability {
      Some(c) => c == capability.identifier(),
      None => true,
    });

  let (desktop_only, mobile_only) = known_plugin
    .map(|p| (p.desktop_only, p.mobile_only))
    .unwrap_or_default();

  let expected_capability_config = if desktop_only {
    Some((
      vec![
        tauri_utils::platform::Target::MacOS.to_string(),
        tauri_utils::platform::Target::Windows.to_string(),
        tauri_utils::platform::Target::Linux.to_string(),
      ],
      "desktop",
    ))
  } else if mobile_only {
    Some((
      vec![
        tauri_utils::platform::Target::Android.to_string(),
        tauri_utils::platform::Target::Ios.to_string(),
      ],
      "mobile",
    ))
  } else {
    None
  };

  let capabilities = if let Some(requested) = &options.capability {
    // the user asked for this capability explicitly, so use it even if its platforms do not match
    let capabilities = capabilities_iter.collect::<Vec<_>>();
    if capabilities.is_empty() {
      crate::error::bail!("Could not find capability `{}`", requested);
    }
    if let Some((expected_platforms, _target_name)) = &expected_capability_config {
      for (capability, path) in &capabilities {
        let platforms_match = capability.platforms().is_some_and(|platforms| {
          platforms
            .iter()
            .all(|p| expected_platforms.contains(&p.to_string()))
        });
        if !platforms_match {
          log::warn!(
            "Capability `{requested}` at {} is not restricted to the platforms {expected_platforms:?} that `{}` supports",
            dunce::simplified(path).display(),
            options.identifier
          );
        }
      }
    }
    capabilities
  } else if let Some((expected_platforms, target_name)) = expected_capability_config {
    let capabilities = capabilities_iter
      .filter(|(capability, _path)| {
        capability.platforms().is_some_and(|platforms| {
          // all platforms must be in the expected platforms list
          platforms
            .iter()
            .all(|p| expected_platforms.contains(&p.to_string()))
        })
      })
      .collect::<Vec<_>>();

    if capabilities.is_empty() {
      let (identifier, capability_path) =
        new_capability_name(&capabilities_dir, target_name, &existing_identifiers);
      log::info!(
        "Capability matching platforms {expected_platforms:?} not found, creating {}",
        capability_path.display()
      );
      let capability = TomlOrJson::Json(serde_json::json!({
        "identifier": identifier,
        "platforms": expected_platforms,
        "windows": ["main"],
        "permissions": [options.identifier]
      }));
      std::fs::write(&capability_path, capability.to_string()?)
        .fs_context("failed to write capability file", capability_path.clone())?;
      log::info!(action = "Added"; "permission `{}` to `{identifier}` at {}", options.identifier, dunce::simplified(&capability_path).display());
      return Ok(());
    }

    capabilities
  } else {
    capabilities_iter.collect::<Vec<_>>()
  };

  let mut capabilities = if capabilities.len() > 1 {
    let selections = select(
      &format!(
        "Choose which capabilities to add the permission `{}` to:",
        options.identifier
      ),
      capabilities
        .iter()
        .map(|(c, p)| {
          let id = c.identifier();
          if id.is_empty() {
            dunce::simplified(p).to_str().unwrap_or_default()
          } else {
            id
          }
        })
        .collect::<Vec<_>>()
        .as_slice(),
    )?;

    if selections.is_empty() {
      crate::error::bail!("You did not select any capabilities to update");
    }

    capabilities
      .into_iter()
      .enumerate()
      .filter(|(idx, _)| selections.contains(idx))
      .map(|(_, capability)| capability)
      .collect()
  } else {
    capabilities
  };

  if capabilities.is_empty() {
    if !existing_identifiers.is_empty() {
      crate::error::bail!(
        "Could not pick a capability to update, choose one by its identifier with `tauri permission add {} <CAPABILITY>`",
        options.identifier
      );
    }
    crate::error::bail!("Could not find a capability to update");
  }

  let mut added = Vec::new();
  let mut invalid = Vec::new();
  for (capability, path) in &mut capabilities {
    if capability.has_permission(&options.identifier) {
      log::info!(
        "Permission `{}` already found in `{}` at {}",
        options.identifier,
        capability.identifier(),
        dunce::simplified(path).display()
      );
    } else if capability.insert_permission(options.identifier.clone()) {
      added.push((path.to_path_buf(), capability.identifier().to_string()));
    } else {
      invalid.push(format!(
        "`{}` at {}",
        capability.identifier(),
        dunce::simplified(path).display()
      ));
    }
  }

  // a file can hold several of the updated capabilities, write it once
  for (file, path) in &files {
    let added = added.iter().filter(|(p, _)| p == path).collect::<Vec<_>>();
    if added.is_empty() {
      continue;
    }
    std::fs::write(path, file.to_string()?)
      .fs_context("failed to write capability file", path.clone())?;
    for (_, identifier) in added {
      log::info!(action = "Added"; "permission `{}` to `{identifier}` at {}", options.identifier, dunce::simplified(path).display());
    }
  }

  if !invalid.is_empty() {
    crate::error::bail!(
      "Could not add permission `{}`, `permissions` is not an array in {}",
      options.identifier,
      invalid.join(", ")
    );
  }

  Ok(())
}

#[cfg(test)]
mod tests {
  use super::{Options, add_permission, new_capability_name};

  /// Adds `fs:default` to all capabilities but `skipped`.
  fn add_to_all_but(skipped: &str, dir: &std::path::Path) -> crate::Result<()> {
    let options = Options {
      identifier: "fs:default".into(),
      capability: None,
    };
    add_permission(options, dir, |_, items| {
      Ok((0..items.len()).filter(|i| items[*i] != skipped).collect())
    })
  }

  #[test]
  fn adds_to_several_capabilities_of_the_same_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("capabilities")).unwrap();
    let path = dir.path().join("capabilities/all.toml");
    let content = |permissions: &str| {
      format!(
        r#"[[capabilities]]
identifier = "a"
permissions = [{permissions}]

# comment
[[capabilities]]
identifier = "b"
permissions = []

[[capabilities]]
identifier = "c"
permissions = [{permissions}]
"#
      )
    };
    std::fs::write(&path, content("")).unwrap();
    add_to_all_but("b", dir.path()).unwrap();
    assert_eq!(
      std::fs::read_to_string(&path).unwrap(),
      content(r#""fs:default""#)
    );
  }

  #[test]
  fn an_invalid_file_does_not_prevent_updating_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let capabilities = dir.path().join("capabilities");
    std::fs::create_dir(&capabilities).unwrap();
    let invalid = r#"{ "identifier": "invalid", "permissions": "core:default" }"#;
    std::fs::write(capabilities.join("invalid.json"), invalid).unwrap();
    for name in ["a", "z"] {
      std::fs::write(
        capabilities.join(format!("{name}.toml")),
        format!("identifier = \"{name}\"\npermissions = []\n"),
      )
      .unwrap();
    }

    let error = add_to_all_but("", dir.path()).unwrap_err().to_string();
    assert!(error.contains("`invalid`"), "{error}");
    let read = |name: &str| std::fs::read_to_string(capabilities.join(name)).unwrap();
    assert_eq!(read("invalid.json"), invalid);
    assert!(read("a.toml").contains("fs:default"));
    assert!(read("z.toml").contains("fs:default"));
  }

  #[test]
  fn new_capability_never_overwrites_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();

    let (identifier, path) = new_capability_name(dir.path(), "desktop", &[]);
    assert_eq!(identifier, "desktop-capability");
    assert_eq!(path, dir.path().join("desktop.json"));

    std::fs::write(dir.path().join("desktop.json"), "{}").unwrap();
    let (identifier, path) = new_capability_name(dir.path(), "desktop", &[]);
    assert_eq!(identifier, "desktop-capability-2");
    assert_eq!(path, dir.path().join("desktop-2.json"));

    // an identifier used by another file is skipped too
    let (identifier, path) =
      new_capability_name(dir.path(), "desktop", &["desktop-capability-2".into()]);
    assert_eq!(identifier, "desktop-capability-3");
    assert_eq!(path, dir.path().join("desktop-3.json"));
  }
}
