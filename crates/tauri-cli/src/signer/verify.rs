// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::path::PathBuf;

use crate::{
  Result,
  error::ErrorExt,
  helpers::updater_signature::{pub_key, verify_file},
};
use clap::Parser;
use tauri_utils::display_path;

#[derive(Debug, Parser)]
#[clap(about = "Verify a file's signature")]
pub struct Options {
  /// Load the public key from a base64 string, as produced by `signer generate`
  #[clap(short = 'k', long, conflicts_with("public_key_path"))]
  public_key: Option<String>,
  /// Load the public key from a file
  #[clap(short = 'f', long, conflicts_with("public_key"))]
  public_key_path: Option<PathBuf>,
  /// Signature to verify against. Defaults to `<file>.sig`
  #[clap(short, long)]
  signature: Option<PathBuf>,
  /// File to verify
  file: PathBuf,
}

pub fn command(options: Options) -> Result<()> {
  let public_key = if let Some(public_key_path) = options.public_key_path {
    std::fs::read_to_string(&public_key_path)
      .fs_context("failed to read public key file", public_key_path)?
  } else if let Some(public_key) = options.public_key {
    public_key
  } else {
    crate::error::bail!("Unable to find the public key. Pass --public-key or --public-key-path.");
  };

  let signature_path = options
    .signature
    .unwrap_or_else(|| options.file.with_added_extension("sig"));

  verify_file(&pub_key(public_key.trim())?, &options.file, signature_path)?;

  println!("The signature is valid for {}", display_path(&options.file));

  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::helpers::updater_signature::{generate_key, secret_key, sign_file};

  fn options(
    public_key: Option<String>,
    public_key_path: Option<PathBuf>,
    file: PathBuf,
  ) -> Options {
    Options {
      public_key,
      public_key_path,
      signature: None,
      file,
    }
  }

  #[test]
  fn verifies_a_signed_file_and_rejects_tampering_and_the_wrong_key() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("artifact.bin");
    std::fs::write(&file, b"updater-bytes").unwrap();

    let keypair = generate_key(Some(String::new())).unwrap();
    let secret = secret_key(&keypair.sk, Some(String::new())).unwrap();
    sign_file(&secret, &file, None).unwrap();

    command(options(Some(keypair.pk.clone()), None, file.clone()))
      .expect("a file signed by this key should verify");

    let key_path = dir.path().join("key.pub");
    std::fs::write(&key_path, &keypair.pk).unwrap();
    command(options(None, Some(key_path), file.clone()))
      .expect("the same public key loaded from a file should verify");

    std::fs::write(&file, b"tampered").unwrap();
    let tampered = command(options(Some(keypair.pk), None, file.clone()))
      .expect_err("a tampered file must fail verification");
    assert!(
      tampered.to_string().contains("not valid"),
      "expected a clear verification error, got {tampered}"
    );

    std::fs::write(&file, b"updater-bytes").unwrap();
    let other = generate_key(Some(String::new())).unwrap();
    let wrong_key = command(options(Some(other.pk), None, file))
      .expect_err("a signature from a different key must fail verification");
    assert!(
      wrong_key.to_string().contains("not valid"),
      "expected a clear verification error, got {wrong_key}"
    );
  }
}
