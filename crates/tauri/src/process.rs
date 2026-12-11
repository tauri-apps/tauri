// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Types and functions related to child processes management.

use crate::Env;

use std::path::PathBuf;

/// Finds the current running binary's path.
///
/// With exception to any following platform-specific behavior, the path is cached as soon as
/// possible, and then used repeatedly instead of querying for a new path every time this function
/// is called.
///
/// # Platform-specific behavior
///
/// ## Linux
///
/// On Linux, this function will **attempt** to detect if it's currently running from a
/// valid [AppImage] and use that path instead.
///
/// ## macOS
///
/// On `macOS`, this function will return an error if the original path contained any symlinks
/// due to less protection on macOS regarding symlinks. This behavior can be disabled by setting the
/// `process-relaunch-dangerous-allow-symlink-macos` feature, although it is *highly discouraged*.
///
/// # Security
///
/// See [`tauri_utils::platform::current_exe`] for possible security implications.
///
/// # Examples
///
/// ```rust,no_run
/// use tauri::{process::current_binary, Env, Manager};
/// let current_binary_path = current_binary(&Env::default()).unwrap();
///
/// tauri::Builder::default()
///   .setup(|app| {
///     let current_binary_path = current_binary(&app.env())?;
///     Ok(())
///   });
/// ```
///
/// [AppImage]: https://appimage.org/
pub fn current_binary(_env: &Env) -> std::io::Result<PathBuf> {
  // if we are running from an AppImage, we ONLY want the set AppImage path
  #[cfg(target_os = "linux")]
  if let Some(app_image_path) = &_env.appimage {
    return Ok(PathBuf::from(app_image_path));
  }

  tauri_utils::platform::current_exe()
}

/// Restarts the currently running binary.
///
/// See [`current_binary`] for platform specific behavior, and
/// [`tauri_utils::platform::current_exe`] for possible security implications.
///
/// # Examples
///
/// ```rust,no_run
/// use tauri::{process::restart, Env, Manager};
///
/// tauri::Builder::default()
///   .setup(|app| {
///     restart(&app.env());
///     Ok(())
///   });
/// ```
pub fn restart(env: &Env) -> ! {
  use std::process::{Command, exit};

  if let Ok(path) = current_binary(env) {
    // on macOS on updates the binary name might have changed
    // so we'll read the Contents/Info.plist file to determine the binary path
    #[cfg(target_os = "macos")]
    restart_macos_app(&path, env);

    if let Err(e) = Command::new(path).args(env.args_os.iter().skip(1)).spawn() {
      log::error!("failed to restart app: {e}");
    }
  }

  exit(0);
}

/// Waits for the process `$1` to exit, for at most 10 seconds, then relaunches the bundle `$3` with
/// `$2` (`/usr/bin/open`), passing the remaining arguments to the app. If that fails, it runs the
/// executable `$4` directly.
#[cfg(target_os = "macos")]
const MACOS_RELAUNCH_SCRIPT: &str = r#"pid=$1 open=$2 bundle=$3 exe=$4
shift 4
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 200 ]; do sleep 0.05; i=$((i + 1)); done
"$open" -n -g "$bundle" --args "$@" || exec "$exe" "$@""#;

#[cfg(target_os = "macos")]
fn restart_macos_app(current_binary: &std::path::Path, env: &Env) {
  use std::process::exit;

  if let Some(macos_directory) = current_binary.parent() {
    if macos_directory.components().next_back()
      != Some(std::path::Component::Normal(std::ffi::OsStr::new("MacOS")))
    {
      return;
    }

    if let Some(contents_directory) = macos_directory.parent() {
      if contents_directory.components().next_back()
        != Some(std::path::Component::Normal(std::ffi::OsStr::new(
          "Contents",
        )))
      {
        return;
      }

      if let Some(bundle_root) = contents_directory.parent() {
        // on updates the binary name might have changed,
        // so we read the Contents/Info.plist file to determine the binary path
        let executable =
          plist::from_file::<_, plist::Dictionary>(contents_directory.join("Info.plist"))
            .ok()
            .and_then(|info_plist| {
              info_plist
                .get("CFBundleExecutable")
                .and_then(|v| v.as_string())
                .map(|binary_name| macos_directory.join(binary_name))
            })
            .unwrap_or_else(|| current_binary.to_path_buf());

        // the new instance must not start while we are still alive: when two instances of the
        // same bundle run at once, the Dock puts the new one on a second tile instead of the
        // pinned one, so a detached shell waits for us to exit before relaunching.
        // It relaunches through LaunchServices so launchd owns the new process (own session and
        // process group, stdio on /dev/null) instead of inheriting our stdio,
        // which aborts the new instance on its first print once the reader of our stdout is gone
        match spawn_macos_relauncher(
          std::path::Path::new("/usr/bin/open"),
          std::process::id(),
          bundle_root,
          &executable,
          env.args_os.iter().skip(1),
        ) {
          Ok(_) => exit(0),
          Err(e) => log::error!("failed to restart app: {e}"),
        }
      }
    }
  }
}

#[cfg(target_os = "macos")]
fn spawn_macos_relauncher<I, S>(
  open: &std::path::Path,
  pid: u32,
  bundle_root: &std::path::Path,
  executable: &std::path::Path,
  args: I,
) -> std::io::Result<std::process::Child>
where
  I: IntoIterator<Item = S>,
  S: AsRef<std::ffi::OsStr>,
{
  use std::os::unix::process::CommandExt;
  use std::process::{Command, Stdio};

  // same reasoning as above: do not share our stdio or process group with the relauncher
  Command::new("/bin/sh")
    .arg("-c")
    .arg(MACOS_RELAUNCH_SCRIPT)
    .arg("sh")
    .arg(pid.to_string())
    .arg(open)
    .arg(bundle_root)
    .arg(executable)
    .args(args)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .process_group(0)
    .spawn()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
  use super::spawn_macos_relauncher;
  use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
  };

  fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tauri-relaunch-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
  }

  fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
  }

  #[test]
  fn relauncher_waits_for_the_old_process_to_exit() {
    let dir = temp_dir("wait");
    let out = dir.join("out");
    // stands in for `open`: records whether the old process (passed as the app's argument) is still alive
    let open = dir.join("open");
    script(
      &open,
      &format!(
        "if kill -0 \"$5\" 2>/dev/null; then s=alive; else s=exited; fi; echo \"$s $*\" > '{}'",
        out.display()
      ),
    );

    let mut old = Command::new("sleep").arg("1").spawn().unwrap();
    let old_pid = old.id();
    let reaper = std::thread::spawn(move || old.wait());

    let started = Instant::now();
    let status = spawn_macos_relauncher(
      &open,
      old_pid,
      Path::new("/Applications/Test.app"),
      Path::new("/nonexistent"),
      [old_pid.to_string()],
    )
    .unwrap()
    .wait()
    .unwrap();
    reaper.join().unwrap().unwrap();

    assert!(status.success());
    assert!(started.elapsed() >= Duration::from_millis(900));
    assert_eq!(
      fs::read_to_string(&out).unwrap().trim(),
      format!("exited -n -g /Applications/Test.app --args {old_pid}")
    );
    let _ = fs::remove_dir_all(&dir);
  }

  #[test]
  fn relauncher_runs_the_executable_when_open_fails() {
    let dir = temp_dir("fallback");
    let out = dir.join("out");
    let exe = dir.join("app");
    script(&exe, &format!("echo \"$*\" > '{}'", out.display()));

    let mut exited = Command::new("true").spawn().unwrap();
    exited.wait().unwrap();

    let status = spawn_macos_relauncher(
      Path::new("/usr/bin/false"),
      exited.id(),
      Path::new("/Applications/Test.app"),
      &exe,
      ["--flag", "two words"],
    )
    .unwrap()
    .wait()
    .unwrap();

    assert!(status.success());
    assert_eq!(fs::read_to_string(&out).unwrap().trim(), "--flag two words");
    let _ = fs::remove_dir_all(&dir);
  }
}
