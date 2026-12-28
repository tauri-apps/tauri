// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use clap::{Parser, Subcommand};

use crate::Result;

pub mod add;
mod ls;
mod new;
pub mod rm;

#[derive(Debug, Parser)]
#[clap(about = "Manage or create permissions for your app or plugin")]
pub struct Cli {
  #[clap(subcommand)]
  command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
  #[clap(alias = "create")]
  New(new::Options),
  Add(add::Options),
  #[clap(alias = "remove")]
  Rm(rm::Options),
  #[clap(alias = "list")]
  Ls(ls::Options),
}

pub fn command(cli: Cli) -> Result<()> {
  match cli.command {
    Commands::New(options) => new::command(options),
    Commands::Add(options) => add::command(options),
    Commands::Rm(options) => rm::command(options),
    Commands::Ls(options) => ls::command(options),
  }
}

/// Returns the capabilities of a TOML file, which holds either one capability or a list,
/// see [`tauri_utils::acl::capability::CapabilityFile`].
fn toml_capabilities_mut(
  document: &mut toml_edit::DocumentMut,
) -> Vec<&mut dyn toml_edit::TableLike> {
  if !document.contains_key("capabilities") {
    return vec![document.as_table_mut()];
  }
  match &mut document["capabilities"] {
    toml_edit::Item::ArrayOfTables(tables) => tables.iter_mut().map(|t| t as _).collect(),
    list => list
      .as_array_mut()
      .into_iter()
      .flat_map(|list| list.iter_mut())
      .filter_map(|c| c.as_inline_table_mut().map(|t| t as _))
      .collect(),
  }
}

/// Returns the capabilities of a JSON file, which holds either one capability or a list,
/// see [`tauri_utils::acl::capability::CapabilityFile`].
fn json_capabilities_mut(value: &mut serde_json::Value) -> Vec<&mut serde_json::Value> {
  let list = if value.get("capabilities").is_some() {
    &mut value["capabilities"]
  } else if value.is_array() {
    value
  } else {
    return vec![value];
  };
  list.as_array_mut().into_iter().flatten().collect()
}
