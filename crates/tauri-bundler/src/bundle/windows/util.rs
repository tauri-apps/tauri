// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

#[cfg(windows)]
use std::io::Write;
#[cfg(windows)]
use std::process::Command;
use std::{
  fs,
  path::{Path, PathBuf},
  sync::Once,
};
use ureq::ResponseExt;

use crate::bundle::settings::{Arch, Settings};
use crate::utils::http_utils::{base_ureq_agent, download_to_writer};

pub const WEBVIEW2_BOOTSTRAPPER_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
pub const WEBVIEW2_OFFLINE_INSTALLER_X86_URL: &str =
  "https://go.microsoft.com/fwlink/?linkid=2099617";
pub const WEBVIEW2_OFFLINE_INSTALLER_X64_URL: &str =
  "https://go.microsoft.com/fwlink/?linkid=2124701";
pub const WEBVIEW2_URL_PREFIX: &str =
  "https://msedge.sf.dl.delivery.mp.microsoft.com/filestreamingservice/files/";
pub const NSIS_OUTPUT_FOLDER_NAME: &str = "nsis";
pub const NSIS_UPDATER_OUTPUT_FOLDER_NAME: &str = "nsis-updater";
pub const WIX_OUTPUT_FOLDER_NAME: &str = "msi";
pub const WIX_UPDATER_OUTPUT_FOLDER_NAME: &str = "msi-updater";

#[cfg(windows)]
const VSWHERE: &[u8] = include_bytes!("vswhere.exe");
const VCTOOLS_REDIST_DIR_ENV_VAR: &str = "VCTOOLS_REDIST_DIR";
#[cfg(windows)]
const VC_REDIST_COMPONENT: &str = "Microsoft.VisualStudio.Component.VC.Redist.14.Latest";

pub fn webview2_guid_path(url: &str) -> crate::Result<(String, String)> {
  let agent = base_ureq_agent();
  let response = agent.head(url).call().map_err(Box::new)?;
  let final_url = response.get_uri().to_string();
  let remaining_url = final_url.strip_prefix(WEBVIEW2_URL_PREFIX).ok_or_else(|| {
    crate::Error::GenericError(format!(
      "WebView2 URL prefix mismatch. Expected `{WEBVIEW2_URL_PREFIX}`, found `{final_url}`."
    ))
  })?;
  let (guid, filename) = remaining_url.split_once('/').ok_or_else(|| {
    crate::Error::GenericError(format!(
      "WebView2 URL format mismatch. Expected `<GUID>/<FILENAME>`, found `{remaining_url}`."
    ))
  })?;
  Ok((guid.into(), filename.into()))
}

pub fn webview2_bootstrapper_cache_path(tools_dir: &Path) -> PathBuf {
  tools_dir.join("MicrosoftEdgeWebview2Setup.exe")
}

pub fn webview2_offline_installer_cache_dir(tools_dir: &Path, arch: &str) -> PathBuf {
  tools_dir.join(arch)
}

/// Writes `dest` via a temporary file in the same directory and atomically renames it into place.
///
/// This prevents interrupted downloads from leaving a partially written file at `dest` that later
/// builds would silently reuse, and avoids clobbering a file persisted concurrently by another
/// build process.
fn write_file_atomically(
  dest: &Path,
  write_fn: impl FnOnce(&mut fs::File) -> crate::Result<()>,
) -> crate::Result<()> {
  let parent = dest.parent().ok_or_else(|| {
    crate::Error::GenericError(format!(
      "cannot determine parent directory for `{}`",
      dest.display()
    ))
  })?;
  fs::create_dir_all(parent)?;

  let mut temp_file = tempfile::Builder::new()
    .prefix(".tmp-")
    .tempfile_in(parent)?;

  write_fn(temp_file.as_file_mut())?;
  temp_file.as_file().sync_all()?;

  match temp_file.persist_noclobber(dest) {
    Ok(_) => Ok(()),
    Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
    Err(err) => {
      #[cfg(unix)]
      {
        // Some Unix filesystems do not support hard links used by `persist_noclobber`.
        err
          .file
          .persist(dest)
          .map(|_| ())
          .map_err(|e| e.error.into())
      }
      #[cfg(not(unix))]
      {
        Err(err.error.into())
      }
    }
  }
}

fn ensure_cached_file(
  file_path: &Path,
  write_fn: impl FnOnce(&mut fs::File) -> crate::Result<()>,
) -> crate::Result<()> {
  if !file_path.exists() {
    write_file_atomically(file_path, write_fn)?;
  }
  Ok(())
}

pub fn download_webview2_bootstrapper(base_path: &Path) -> crate::Result<PathBuf> {
  let file_path = webview2_bootstrapper_cache_path(base_path);
  ensure_cached_file(&file_path, |file| {
    download_to_writer(WEBVIEW2_BOOTSTRAPPER_URL, file)
  })?;
  Ok(file_path)
}

pub fn download_webview2_offline_installer(base_path: &Path, arch: &str) -> crate::Result<PathBuf> {
  let url = if arch == "x64" {
    WEBVIEW2_OFFLINE_INSTALLER_X64_URL
  } else {
    WEBVIEW2_OFFLINE_INSTALLER_X86_URL
  };
  let (guid, filename) = webview2_guid_path(url)?;
  let dir_path = base_path.join(guid);
  let file_path = dir_path.join(filename);
  ensure_cached_file(&file_path, |file| download_to_writer(url, file))?;
  Ok(file_path)
}

/// Finds the Visual C++ runtime DLLs for the given architecture.
pub fn vc_runtime_dlls(arch: Arch) -> crate::Result<Vec<PathBuf>> {
  let arch = vc_runtime_arch(arch)?;
  let redist_dir = vc_redist_dir()?;
  let runtime_dir = vc_runtime_dir(&redist_dir, arch)?;

  let dlls = glob::glob(&glob_path(&runtime_dir, "*.dll"))?.collect::<Result<Vec<_>, _>>()?;
  if dlls.is_empty() {
    return Err(crate::Error::GenericError(format!(
      "no Visual C++ runtime DLLs found in `{}`",
      runtime_dir.display()
    )));
  }

  Ok(dlls)
}

#[inline(always)]
fn vc_runtime_arch(arch: Arch) -> crate::Result<&'static str> {
  match arch {
    Arch::X86_64 => Ok("x64"),
    Arch::X86 => Ok("x86"),
    Arch::AArch64 => Ok("arm64"),
    _ => Err(crate::Error::GenericError(
      "bundling the Visual C++ runtime is only supported for Windows x86, x64 and arm64 targets"
        .into(),
    )),
  }
}

#[cfg(windows)]
fn visual_studio_dir() -> crate::Result<PathBuf> {
  let vswhere = vswhere_path()?;

  let output = Command::new(&*vswhere)
    .args([
      "-latest",
      "-prerelease",
      "-products",
      "*",
      "-requires",
      VC_REDIST_COMPONENT,
      "-property",
      "installationPath",
      "-format",
      "value",
      "-utf8",
    ])
    .output()?;

  if !output.status.success() {
    return Err(crate::Error::GenericError(format!(
      "failed to locate Visual Studio with the {VC_REDIST_COMPONENT} component"
    )));
  }

  let stdout = String::from_utf8_lossy(&output.stdout);
  let Some(vs_dir) = stdout.lines().map(str::trim).find(|line| !line.is_empty()) else {
    return Err(crate::Error::GenericError(format!(
      "failed to locate Visual Studio with the {VC_REDIST_COMPONENT} component"
    )));
  };

  Ok(PathBuf::from(vs_dir))
}

fn vc_redist_dir() -> crate::Result<PathBuf> {
  if let Ok(redist_dir) = std::env::var(VCTOOLS_REDIST_DIR_ENV_VAR) {
    return Ok(PathBuf::from(redist_dir));
  }

  #[cfg(windows)]
  {
    let vs_dir = visual_studio_dir()?;
    Ok(vs_dir.join("VC/Redist/MSVC"))
  }

  #[cfg(not(windows))]
  {
    Err(crate::Error::GenericError(format!(
      "failed to find Visual C++ runtime redist directory; set {VCTOOLS_REDIST_DIR_ENV_VAR} when bundling the Visual C++ runtime from non-Windows hosts"
    )))
  }
}

fn vc_runtime_dir(redist_dir: &Path, arch: &str) -> crate::Result<PathBuf> {
  let Some(latest_version_dir) = latest_vc_redist_version_dir(redist_dir)? else {
    return Err(crate::Error::GenericError(format!(
      "failed to find Visual C++ runtime versions in `{}`",
      redist_dir.display()
    )));
  };

  let arch_dir = latest_version_dir.join(arch);
  let Some(runtime_dir) = glob::glob(&glob_path(&arch_dir, "Microsoft.VC*.CRT"))?
    .filter_map(Result::ok)
    .find(|path| path.is_dir())
  else {
    return Err(crate::Error::GenericError(format!(
      "failed to find Visual C++ runtime directory for `{arch}` in `{}`",
      arch_dir.display()
    )));
  };

  Ok(runtime_dir)
}

fn latest_vc_redist_version_dir(redist_dir: &Path) -> crate::Result<Option<PathBuf>> {
  let dir = fs::read_dir(redist_dir)?
    .flatten()
    .map(|entry| entry.path())
    .filter(|path| path.is_dir())
    .filter_map(|path| {
      let version = path
        .file_name()?
        .to_str()?
        .parse::<semver::Version>()
        .ok()?;
      Some((version, path))
    })
    .max_by(|(a, _), (b, _)| a.cmp(b))
    .map(|(_, path)| path);
  Ok(dir)
}

/// Builds a glob pattern from a literal base path and an unescaped glob suffix.
///
/// The base path is escaped so Visual Studio paths containing glob metacharacters are treated as
/// literal directories, while `pattern` remains active glob syntax.
fn glob_path(path: &Path, pattern: &str) -> String {
  PathBuf::from(glob::Pattern::escape(&path.to_string_lossy()))
    .join(pattern)
    .to_string_lossy()
    .into_owned()
}

/// Writes the bundled `vswhere.exe` to a new temporary file and returns its path.
///
/// Each call creates a uniquely named file, so a pre-existing or half-written `vswhere.exe` in the
/// temp directory is never executed. The file is deleted when the returned path is dropped.
#[cfg(windows)]
pub fn vswhere_path() -> crate::Result<tempfile::TempPath> {
  let mut file = tempfile::Builder::new()
    .prefix("vswhere-")
    .suffix(".exe")
    .tempfile()?;
  file.write_all(VSWHERE)?;
  file.as_file().sync_all()?;
  // close the handle so the executable can be launched
  Ok(file.into_temp_path())
}

#[cfg(target_os = "windows")]
pub fn processor_architecture<'a>() -> Option<&'a str> {
  use windows_sys::Win32::System::SystemInformation::{
    GetNativeSystemInfo, PROCESSOR_ARCHITECTURE_AMD64, PROCESSOR_ARCHITECTURE_ARM,
    PROCESSOR_ARCHITECTURE_ARM64, PROCESSOR_ARCHITECTURE_INTEL, SYSTEM_INFO,
  };

  let mut system_info: SYSTEM_INFO = unsafe { std::mem::zeroed() };
  unsafe { GetNativeSystemInfo(&mut system_info) };
  match unsafe { system_info.Anonymous.Anonymous.wProcessorArchitecture } {
    PROCESSOR_ARCHITECTURE_INTEL => Some("x86"),
    PROCESSOR_ARCHITECTURE_AMD64 => Some("x64"),
    PROCESSOR_ARCHITECTURE_ARM => Some("arm"),
    PROCESSOR_ARCHITECTURE_ARM64 => Some("arm64"),
    _ => None,
  }
}

/// Returns the directory where the NSIS and WiX toolsets are cached, along with the WebView2
/// installers that the Windows bundlers download.
///
/// This is `<local tools directory>/.tauri` when `bundle > useLocalToolsDir` is enabled,
/// and `<cache dir>/tauri` otherwise.
///
/// NSIS and WiX are 32-bit programs. When the cache dir is inside the Windows system directory,
/// which is the case for the `SYSTEM` account (`C:\Windows\System32\config\systemprofile`) that
/// CI runners and build agents installed as Windows services usually run as, WOW64 file system
/// redirection makes those tools look for their own files in `C:\Windows\SysWOW64` instead, and
/// bundling fails with errors like `Unable to start child process, error 0x2`. In that case the
/// tools are stored in the project output directory instead, as they are when there's no cache
/// dir, and if that is inside the system directory too, this returns an error.
pub fn tools_directory(settings: &Settings) -> crate::Result<PathBuf> {
  select_tools_directory(
    settings.local_tools_directory(),
    dirs::cache_dir(),
    settings.project_out_directory(),
    wow64_redirected_system_directory().as_deref(),
  )
}

/// Picks the [`tools_directory`]. `system_dir` is the Windows system directory if NSIS and WiX are
/// redirected away from it.
fn select_tools_directory(
  local_tools_directory: Option<&Path>,
  cache_dir: Option<PathBuf>,
  project_out_directory: &Path,
  system_dir: Option<&Path>,
) -> crate::Result<PathBuf> {
  let is_redirected = |path: &Path| {
    system_dir.is_some_and(|system_dir| starts_with_ignore_ascii_case(path, system_dir))
  };

  let tools_path = match (local_tools_directory, cache_dir) {
    (Some(local_tools_directory), _) => local_tools_directory.join(".tauri"),
    (None, Some(cache_dir)) if !is_redirected(&cache_dir) => cache_dir.join("tauri"),
    (None, cache_dir) => {
      let tools_path = project_out_directory.join(".tauri");
      if let Some(cache_dir) = cache_dir {
        // both the NSIS and the MSI bundlers, and their updater variants, ask for this directory
        static WARNING: Once = Once::new();
        WARNING.call_once(|| {
          log::warn!(
            "The cache directory {} is inside the Windows system directory, where 32-bit tools like NSIS and WiX can't find their own files because of WOW64 file system redirection, so the bundler tools will be stored in {} instead. To share them across build profiles and targets in `target/.tauri` and silence this warning, set `bundle > useLocalToolsDir` to `true`.",
            cache_dir.display(),
            tools_path.display()
          )
        });
      }
      tools_path
    }
  };

  if is_redirected(&tools_path) {
    return Err(crate::Error::GenericError(format!(
      "The bundler tools directory {} is inside the Windows system directory, where WOW64 file system redirection stops 32-bit programs like NSIS and WiX from finding files. Move the project and its target directory out of the system directory.",
      tools_path.display()
    )));
  }

  Ok(tools_path)
}

/// There's no WOW64 file system redirection outside of Windows.
#[cfg(not(target_os = "windows"))]
fn wow64_redirected_system_directory() -> Option<PathBuf> {
  None
}

/// Returns the Windows system directory (usually `C:\Windows\System32`) if the 32-bit x86 NSIS and
/// WiX see a different one than this process, that is, unless this is a 32-bit x86 build too,
/// which is either redirected the same way or runs on a 32-bit Windows that doesn't redirect.
#[cfg(target_os = "windows")]
fn wow64_redirected_system_directory() -> Option<PathBuf> {
  use std::{ffi::OsString, os::windows::ffi::OsStringExt};
  use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

  if cfg!(target_arch = "x86") {
    return None;
  }

  let mut buffer = [0u16; 260];
  let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
  if len == 0 || len >= buffer.len() {
    return None;
  }
  Some(PathBuf::from(OsString::from_wide(&buffer[..len])))
}

/// Like [`Path::starts_with`] but ignores ASCII case, since Windows paths are case insensitive.
fn starts_with_ignore_ascii_case(path: &Path, base: &Path) -> bool {
  let mut path = path.components();
  base.components().all(|base| {
    path
      .next()
      .is_some_and(|path| path.as_os_str().eq_ignore_ascii_case(base.as_os_str()))
  })
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
  use super::*;

  #[test]
  fn system_profile_cache_dir_is_inside_the_system_directory() {
    let system_dir = Path::new(r"C:\Windows\System32");
    assert!(starts_with_ignore_ascii_case(
      Path::new(r"C:\WINDOWS\system32\config\systemprofile\AppData\Local\tauri"),
      system_dir
    ));
    assert!(starts_with_ignore_ascii_case(
      Path::new(r"c:\windows\system32"),
      system_dir
    ));
  }

  #[test]
  fn user_cache_dir_is_not_inside_the_system_directory() {
    let system_dir = Path::new(r"C:\Windows\System32");
    for path in [
      r"C:\Users\runneradmin\AppData\Local\tauri",
      r"C:\Windows\SysWOW64\config\systemprofile\AppData\Local\tauri",
      r"C:\Windows\System32Extra\tauri",
      r"C:\Windows",
      r"D:\Windows\System32\tauri",
    ] {
      assert!(
        !starts_with_ignore_ascii_case(Path::new(path), system_dir),
        "{path}"
      );
    }
  }

  const SYSTEM_DIR: &str = r"C:\Windows\System32";
  const SYSTEM_CACHE_DIR: &str = r"C:\Windows\System32\config\systemprofile\AppData\Local";
  const USER_CACHE_DIR: &str = r"C:\Users\runneradmin\AppData\Local";
  const OUT_DIR: &str = r"C:\app\target\release";

  fn select(
    local_tools_directory: Option<&str>,
    cache_dir: Option<&str>,
    project_out_directory: &str,
    system_dir: Option<&str>,
  ) -> crate::Result<PathBuf> {
    select_tools_directory(
      local_tools_directory.map(Path::new),
      cache_dir.map(PathBuf::from),
      Path::new(project_out_directory),
      system_dir.map(Path::new),
    )
  }

  #[test]
  fn local_tools_directory_takes_precedence() {
    let tools_dir = select(
      Some(r"C:\app\target"),
      Some(SYSTEM_CACHE_DIR),
      OUT_DIR,
      Some(SYSTEM_DIR),
    );
    assert_eq!(tools_dir.unwrap(), Path::new(r"C:\app\target\.tauri"));
  }

  #[test]
  fn user_cache_dir_is_used() {
    let tools_dir = select(None, Some(USER_CACHE_DIR), OUT_DIR, Some(SYSTEM_DIR));
    assert_eq!(
      tools_dir.unwrap(),
      Path::new(r"C:\Users\runneradmin\AppData\Local\tauri")
    );
  }

  #[test]
  fn system_profile_cache_dir_falls_back_to_the_project_out_directory() {
    let tools_dir = select(None, Some(SYSTEM_CACHE_DIR), OUT_DIR, Some(SYSTEM_DIR));
    assert_eq!(
      tools_dir.unwrap(),
      Path::new(r"C:\app\target\release\.tauri")
    );
  }

  #[test]
  fn system_profile_cache_dir_is_used_without_redirection() {
    let tools_dir = select(None, Some(SYSTEM_CACHE_DIR), OUT_DIR, None);
    assert_eq!(
      tools_dir.unwrap(),
      Path::new(SYSTEM_CACHE_DIR).join("tauri")
    );
  }

  #[test]
  fn missing_cache_dir_falls_back_to_the_project_out_directory() {
    let tools_dir = select(None, None, OUT_DIR, Some(SYSTEM_DIR));
    assert_eq!(
      tools_dir.unwrap(),
      Path::new(r"C:\app\target\release\.tauri")
    );
  }

  #[test]
  fn tools_directory_inside_the_system_directory_is_an_error() {
    let system_profile_target =
      r"C:\Windows\System32\config\systemprofile\Jenkins\workspace\app\target";
    let system_profile_out_dir = format!(r"{system_profile_target}\release");
    assert!(
      select(
        None,
        Some(SYSTEM_CACHE_DIR),
        &system_profile_out_dir,
        Some(SYSTEM_DIR)
      )
      .is_err()
    );
    assert!(select(Some(system_profile_target), None, OUT_DIR, Some(SYSTEM_DIR)).is_err());
  }

  #[test]
  fn system_directory_is_redirected_unless_this_is_an_x86_build() {
    let system_dir = wow64_redirected_system_directory();
    if cfg!(target_arch = "x86") {
      assert_eq!(system_dir, None);
    } else {
      let system_dir = system_dir.expect("failed to get the system directory");
      let expected = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
      assert!(starts_with_ignore_ascii_case(&system_dir, &expected));
      assert!(starts_with_ignore_ascii_case(&expected, &system_dir));
    }
  }
}

#[cfg(test)]
mod webview2_cache_tests {
  use super::*;
  use std::io::Write;

  #[test]
  fn webview2_cache_paths_resolve_inside_tools_directory() {
    let tools_dir = Path::new("cache").join("tauri");
    assert_eq!(
      webview2_bootstrapper_cache_path(&tools_dir),
      tools_dir.join("MicrosoftEdgeWebview2Setup.exe")
    );
    assert_eq!(
      webview2_offline_installer_cache_dir(&tools_dir, "x64"),
      tools_dir.join("x64")
    );
    assert_eq!(
      webview2_offline_installer_cache_dir(&tools_dir, "x86"),
      tools_dir.join("x86")
    );
  }

  #[test]
  fn ensure_cached_file_writes_atomically_and_reuses_cached_entry() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir
      .path()
      .join("x64")
      .join("guid-1")
      .join("MicrosoftEdgeWebView2RuntimeInstallerX64.exe");

    ensure_cached_file(&dest, |file| {
      file.write_all(b"complete installer payload")?;
      Ok(())
    })
    .unwrap();

    assert_eq!(fs::read(&dest).unwrap(), b"complete installer payload");
    let entries: Vec<_> = fs::read_dir(dest.parent().unwrap())
      .unwrap()
      .map(|entry| entry.unwrap().file_name())
      .collect();
    assert_eq!(entries, vec![dest.file_name().unwrap().to_os_string()]);

    ensure_cached_file(&dest, |_file| {
      panic!("cached file should be reused without re-downloading");
    })
    .unwrap();
  }

  #[test]
  fn ensure_cached_file_does_not_leave_corrupt_entry_on_failed_write() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir
      .path()
      .join("x64")
      .join("guid-2")
      .join("MicrosoftEdgeWebView2RuntimeInstallerX64.exe");

    let err = ensure_cached_file(&dest, |file| {
      file.write_all(b"partial corrupt bytes")?;
      Err(crate::Error::GenericError(
        "simulated interrupted download".into(),
      ))
    });
    assert!(err.is_err());
    assert!(!dest.exists());

    let leftover: Vec<_> = fs::read_dir(dest.parent().unwrap())
      .unwrap()
      .collect::<Result<Vec<_>, _>>()
      .unwrap();
    assert!(
      leftover.is_empty(),
      "temporary file should be cleaned up on failure"
    );

    ensure_cached_file(&dest, |file| {
      file.write_all(b"valid installer bytes")?;
      Ok(())
    })
    .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"valid installer bytes");
  }

  #[test]
  fn write_file_atomically_keeps_existing_file_on_concurrent_race() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir
      .path()
      .join("x64")
      .join("guid-3")
      .join("MicrosoftEdgeWebView2RuntimeInstallerX64.exe");

    write_file_atomically(&dest, |file| {
      file.write_all(b"second writer")?;
      // Simulate a concurrent build persisting the destination first.
      fs::write(&dest, b"first writer")?;
      Ok(())
    })
    .unwrap();

    assert_eq!(fs::read(&dest).unwrap(), b"first writer");
    let entries: Vec<_> = fs::read_dir(dest.parent().unwrap())
      .unwrap()
      .map(|entry| entry.unwrap().file_name())
      .collect();
    assert_eq!(entries, vec![dest.file_name().unwrap().to_os_string()]);
  }
}
