// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use crate::{Cli, ErrorExt, Result};
use clap::{Arg, ArgAction, ArgMatches, Command, CommandFactory, value_parser};
use std::{collections::BTreeMap, ffi::OsStr, fs, path::PathBuf};

pub(crate) fn arg() -> Arg {
  Arg::new("load_env_file")
    .long("env-file")
    .value_name("PATH")
    .value_parser(value_parser!(PathBuf))
    .action(ArgAction::Append)
    .help("Load environment variables from a file. Later files override earlier ones, but never existing environment variables")
}

// The first pass only locates paths. In particular, parsing a ConfigValue
// would consume --config /dev/stdin before the actual invocation.
fn scan(command: Command) -> Command {
  command
    .mut_args(|arg| {
      if arg.get_id() == "config" {
        arg.value_parser(value_parser!(std::ffi::OsString))
      } else {
        arg
      }
    })
    .mut_subcommands(scan)
}

pub(crate) fn paths(mut command: &ArgMatches) -> Option<clap::parser::ValuesRef<'_, PathBuf>> {
  while let Some((_, subcommand)) = command.subcommand() {
    command = subcommand;
  }
  command.try_get_many("load_env_file").ok().flatten()
}

/// Read the environment for a CLI invocation before starting any threads.
/// The caller applies these values in a dedicated CLI process.
#[doc(hidden)]
pub fn env_file_vars(args: &[impl AsRef<OsStr>]) -> Result<Option<BTreeMap<String, String>>> {
  if !args.iter().any(|arg| {
    let arg = arg.as_ref();
    arg == "--env-file" || arg.as_encoded_bytes().starts_with(b"--env-file=")
  }) {
    return Ok(None);
  }

  // Let clap distinguish our paths from e.g. arguments passed to a runner.
  // Leave help, version and usage errors to the normal CLI entry point.
  let Ok(matches) = scan(Cli::command()).try_get_matches_from(args.iter().map(AsRef::as_ref))
  else {
    return Ok(None);
  };
  let Some(paths) = paths(&matches) else {
    return Ok(None);
  };
  let mut vars = BTreeMap::new();
  for path in paths {
    let file = fs::read_to_string(path).fs_context("failed to read environment file", path)?;
    // Never include the line or its value in diagnostics.
    parse(&file, &mut vars).map_err(|line| {
      crate::Error::GenericError(format!(
        "invalid environment entry at {}:{line}",
        path.display()
      ))
    })?;
  }
  vars.retain(|key, _| std::env::var_os(key).is_none());
  Ok(Some(vars))
}

fn parse(input: &str, vars: &mut BTreeMap<String, String>) -> std::result::Result<(), usize> {
  let mut lines = input
    .strip_prefix('\u{feff}')
    .unwrap_or(input)
    .lines()
    .enumerate();
  while let Some((index, line)) = lines.next() {
    let line = line.trim_start();
    if line.is_empty() || line.starts_with('#') {
      continue;
    }
    let line = line
      .strip_prefix("export ")
      .or_else(|| line.strip_prefix("export\t"))
      .unwrap_or(line);
    let (key, value) = line.split_once('=').ok_or(index + 1)?;
    let key = key.trim();
    if key.is_empty()
      || !key
        .bytes()
        .enumerate()
        .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i != 0 && b.is_ascii_digit()))
    {
      return Err(index + 1);
    }

    let value = parse_value(value.trim_start(), &mut lines).ok_or(index + 1)?;
    if value.contains('\0') {
      return Err(index + 1);
    }
    let key = if cfg!(windows) {
      key.to_ascii_uppercase()
    } else {
      key.to_owned()
    };
    vars.insert(key, value);
  }
  Ok(())
}

// Keep values literal (notably dollar signs in signing passwords). Only
// double-quoted values interpret escapes, including the signer's key format.
fn parse_value<'a>(
  value: &'a str,
  lines: &mut impl Iterator<Item = (usize, &'a str)>,
) -> Option<String> {
  let Some(quote @ ('\'' | '"')) = value.chars().next() else {
    let comment = value
      .match_indices('#')
      .find(|(i, _)| *i == 0 || value[..*i].ends_with(char::is_whitespace));
    return Some(
      value[..comment.map_or(value.len(), |(i, _)| i)]
        .trim_end()
        .to_owned(),
    );
  };
  let mut result = String::new();
  let mut chars = value[1..].chars();
  loop {
    while let Some(ch) = chars.next() {
      if ch == quote {
        let rest = chars.as_str().trim_start();
        return (rest.is_empty() || rest.starts_with('#')).then_some(result);
      }
      if quote == '"' && ch == '\\' {
        match chars.next()? {
          'n' => result.push('\n'),
          'r' => result.push('\r'),
          't' => result.push('\t'),
          ch @ ('\\' | '"') => result.push(ch),
          ch => {
            result.push('\\');
            result.push(ch);
          }
        }
      } else {
        result.push(ch);
      }
    }
    chars = lines.next()?.1.chars();
    result.push('\n');
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_signing_values_without_expanding_them() {
    let mut vars = BTreeMap::new();
    parse("A=old", &mut vars).unwrap();
    parse(
      concat!(
        "\u{feff}# signing\r\n\r\nexport A = key=value # ignored\r\n",
        "B=' $A # \\n '\r\nC=\r\n",
        "D=\"line 1\\nline 2\\\\key\\\"=$A#\" # ignored\r\n",
        "E=\"  one  \r\n two  \"\r\nF=one#two\r\n",
      ),
      &mut vars,
    )
    .unwrap();
    assert_eq!(vars["A"], "key=value");
    assert_eq!(vars["B"], " $A # \\n ");
    assert_eq!(vars["C"], "");
    assert_eq!(vars["D"], "line 1\nline 2\\key\"=$A#");
    assert_eq!(vars["E"], "  one  \n two  ");
    assert_eq!(vars["F"], "one#two");
  }

  #[test]
  fn rejects_invalid_entries_with_their_line_number() {
    for bad in [
      "NO_VALUE",
      "=empty",
      "1KEY=value",
      "KEY=a\0b",
      "KEY='a'junk",
      "KEY=\"unterminated",
    ] {
      assert_eq!(
        parse(&format!("# valid\n{bad}"), &mut BTreeMap::new()),
        Err(2)
      );
    }
  }

  #[test]
  fn embedded_calls_cannot_silently_ignore_an_env_file() {
    let error = crate::try_run(["build", "--env-file", "missing.env"], None).unwrap_err();
    assert!(error.to_string().contains("--env-file"));
  }

  #[test]
  fn preflight_does_not_read_config_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.env");
    let config = dir.path().join("missing.json");
    let args = [
      "build",
      "--config",
      config.to_str().unwrap(),
      "--env-file",
      path.to_str().unwrap(),
    ];
    let err = env_file_vars(&args).unwrap_err();
    assert!(err.to_string().contains("missing.env"));
  }

  #[test]
  fn only_selected_commands_load_files() {
    for args in [
      &["build", "--help", "--env-file", "missing.env"][..],
      &["dev", "--", "--env-file", "missing.env"],
      &["build", "--", "--env-file=missing.env"],
      &["signer", "generate", "--env-file", "missing.env"],
    ] {
      assert!(env_file_vars(args).unwrap().is_none());
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.env");
    for platform in std::iter::once("android").chain(cfg!(target_os = "macos").then_some("ios")) {
      for command in ["dev", "build"] {
        let err =
          env_file_vars(&[platform, command, "--env-file", path.to_str().unwrap()]).unwrap_err();
        assert!(err.to_string().contains("missing.env"));
      }
    }
  }
}
