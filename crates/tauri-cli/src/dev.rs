// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use crate::{
  CommandExt, ConfigValue, Error, Result,
  error::{Context, ErrorExt},
  helpers::{
    app_paths::Dirs,
    command_env,
    config::{BeforeDevCommand, ConfigMetadata, FrontendDist, get_config, reload_config},
  },
  info::plugins::check_mismatched_packages,
  interface::{AppInterface, ExitReason},
};

use clap::{ArgAction, Parser};
use shared_child::SharedChild;
use tauri_utils::{config::RunnerConfig, platform::Target};

use std::{
  env::set_current_dir,
  net::{IpAddr, Ipv4Addr},
  path::PathBuf,
  process::{Command, Stdio, exit},
  sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
  },
};

mod builtin_dev_server;

static BEFORE_DEV: OnceLock<SharedChild> = OnceLock::new();
static KILL_BEFORE_DEV_FLAG: AtomicBool = AtomicBool::new(false);

/// Windows job object owning the `beforeDevCommand` process tree.
///
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` lets the OS terminate the whole tree
/// when the CLI process exits (even when killed abruptly), and
/// [`BeforeDevJob::terminate`] tears it down without walking parent PIDs, so
/// recycled boot-time PIDs can no longer drag the kill into unrelated
/// processes such as `services.exe`.
#[cfg(windows)]
struct BeforeDevJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for BeforeDevJob {}
#[cfg(windows)]
unsafe impl Sync for BeforeDevJob {}

#[cfg(windows)]
impl BeforeDevJob {
  fn new(pid: u32) -> Option<Self> {
    unsafe {
      use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
          JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
          },
          Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
        },
      };

      let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
      if job.is_null() || job == INVALID_HANDLE_VALUE {
        return None;
      }

      let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
      info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
      if SetInformationJobObject(
        job,
        JobObjectExtendedLimitInformation,
        std::ptr::addr_of!(info).cast::<core::ffi::c_void>(),
        std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
      ) == 0
      {
        CloseHandle(job);
        return None;
      }

      let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
      if process.is_null() || process == INVALID_HANDLE_VALUE {
        CloseHandle(job);
        return None;
      }
      let assigned = AssignProcessToJobObject(job, process) != 0;
      CloseHandle(process);
      if !assigned {
        CloseHandle(job);
        return None;
      }

      Some(Self(job))
    }
  }

  fn terminate(&self) {
    unsafe {
      windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 0);
    }
  }
}

#[cfg(windows)]
impl Drop for BeforeDevJob {
  fn drop(&mut self) {
    unsafe {
      windows_sys::Win32::Foundation::CloseHandle(self.0);
    }
  }
}

#[cfg(windows)]
static BEFORE_DEV_JOB: OnceLock<BeforeDevJob> = OnceLock::new();

#[cfg(unix)]
const KILL_CHILDREN_SCRIPT: &[u8] = include_bytes!("../scripts/kill-children.sh");

pub const TAURI_CLI_BUILTIN_WATCHER_IGNORE_FILE: &[u8] =
  include_bytes!("../tauri-dev-watcher.gitignore");

#[derive(Debug, Clone, Parser)]
#[clap(
  about = "Run your app in development mode",
  long_about = "Run your app in development mode with hot-reloading for the Rust code. It makes use of the `build.devUrl` property from your `tauri.conf.json` file. It also runs your `build.beforeDevCommand` which usually starts your frontend devServer.",
  trailing_var_arg(true)
)]
pub struct Options {
  /// Binary to use to run the application
  #[clap(short, long)]
  pub runner: Option<RunnerConfig>,
  /// Target triple to build against
  #[clap(short, long)]
  pub target: Option<String>,
  /// List of cargo features to activate
  #[clap(short, long, action = ArgAction::Append, num_args(0..), value_delimiter = ',')]
  pub features: Vec<String>,
  /// Exit on panic
  #[clap(short, long)]
  pub exit_on_panic: bool,
  /// JSON strings or paths to JSON, JSON5 or TOML files to merge with the default configuration file
  ///
  /// Configurations are merged in the order they are provided, which means a particular value overwrites previous values when a config key-value pair conflicts.
  ///
  /// Note that a platform-specific file is looked up and merged with the default file by default
  /// (tauri.macos.conf.json, tauri.linux.conf.json, tauri.windows.conf.json, tauri.android.conf.json and tauri.ios.conf.json)
  /// but you can use this for more specific use cases such as different build flavors.
  #[clap(short, long)]
  pub config: Vec<ConfigValue>,
  /// Run the code in release mode
  #[clap(long = "release")]
  pub release_mode: bool,
  /// Command line arguments passed to the runner.
  /// Use `--` to explicitly mark the start of the arguments. Arguments after a second `--` are passed to the application
  /// e.g. `tauri dev -- [runnerArgs] -- [appArgs]`.
  pub args: Vec<String>,
  /// Skip waiting for the frontend dev server to start before building the tauri application.
  #[clap(long, env = "TAURI_CLI_NO_DEV_SERVER_WAIT")]
  pub no_dev_server_wait: bool,
  /// Disable the file watcher.
  #[clap(long)]
  pub no_watch: bool,
  /// Additional paths to watch for changes.
  #[clap(long)]
  pub additional_watch_folders: Vec<PathBuf>,

  /// Disable the built-in dev server for static files.
  #[clap(long)]
  pub no_dev_server: bool,
  /// Specify port for the built-in dev server for static files. Defaults to 1430.
  #[clap(long, env = "TAURI_CLI_PORT")]
  pub port: Option<u16>,

  #[clap(skip)]
  pub host: Option<IpAddr>,
}

pub fn command(options: Options) -> Result<()> {
  let dirs = crate::helpers::app_paths::resolve_dirs();

  let r = command_internal(options, dirs);
  if r.is_err() {
    kill_before_dev_process();
  }
  r
}

fn command_internal(mut options: Options, dirs: Dirs) -> Result<()> {
  let target = options
    .target
    .as_deref()
    .map(Target::from_triple)
    .unwrap_or_else(Target::current);

  let mut config = get_config(
    target,
    &options.config.iter().map(|c| &c.0).collect::<Vec<_>>(),
    dirs.tauri,
  )?;

  let mut interface = AppInterface::new(&config, options.target.clone(), dirs.tauri)?;

  setup(&interface, &mut options, &mut config, &dirs)?;

  let exit_on_panic = options.exit_on_panic;
  let no_watch = options.no_watch;
  interface.dev(
    &mut config,
    options.into(),
    move |status, reason| on_app_exit(status, reason, exit_on_panic, no_watch),
    &dirs,
  )
}

pub fn setup(
  interface: &AppInterface,
  options: &mut Options,
  config: &mut ConfigMetadata,
  dirs: &Dirs,
) -> Result<()> {
  std::thread::spawn(|| {
    if let Err(error) = check_mismatched_packages(dirs.frontend, dirs.tauri) {
      log::error!("{error}");
    }
  });

  set_current_dir(dirs.tauri).context("failed to set current directory")?;

  if let Some(before_dev) = config.build.before_dev_command.clone() {
    let (script, script_cwd, wait) = match before_dev {
      BeforeDevCommand::Script(s) if s.is_empty() => (None, None, false),
      BeforeDevCommand::Script(s) => (Some(s), None, false),
      BeforeDevCommand::ScriptWithOptions { script, cwd, wait } => {
        (Some(script), cwd.map(Into::into), wait)
      }
    };
    let cwd = script_cwd.unwrap_or_else(|| dirs.frontend.to_owned());
    if let Some(before_dev) = script {
      log::info!(action = "Running"; "BeforeDevCommand (`{}`)", before_dev);
      let mut env = command_env(true);
      env.extend(interface.env());

      #[cfg(windows)]
      let mut command = {
        let mut command = Command::new("cmd");
        command
          .arg("/S")
          .arg("/C")
          .arg(&before_dev)
          .current_dir(cwd)
          .envs(env);
        command
      };
      #[cfg(not(windows))]
      let mut command = {
        let mut command = Command::new("sh");
        command
          .arg("-c")
          .arg(&before_dev)
          .current_dir(cwd)
          .envs(env);
        command
      };

      if wait {
        let status = command.piped().map_err(|error| Error::CommandFailed {
          command: format!(
            "`{before_dev}` with `{}`",
            if cfg!(windows) { "cmd /S /C" } else { "sh -c" }
          ),
          error,
        })?;
        if !status.success() {
          crate::error::bail!(
            "beforeDevCommand `{}` failed with exit code {}",
            before_dev,
            status.code().unwrap_or_default()
          );
        }
      } else {
        command.stdin(Stdio::piped());
        command.stdout(os_pipe::dup_stdout().unwrap());
        command.stderr(os_pipe::dup_stderr().unwrap());

        let child = SharedChild::spawn(&mut command).map_err(|error| Error::CommandFailed {
          command: format!(
            "`{before_dev}` with `{}`",
            if cfg!(windows) { "cmd /S /C" } else { "sh -c" }
          ),
          error,
        })?;

        #[cfg(windows)]
        if let Some(job) = BeforeDevJob::new(child.id()) {
          let _ = BEFORE_DEV_JOB.set(job);
        }

        let child = BEFORE_DEV.get_or_init(move || child);
        std::thread::spawn(move || {
          let status = child
            .wait()
            .expect("failed to wait on \"beforeDevCommand\"");
          if !(status.success() || KILL_BEFORE_DEV_FLAG.load(Ordering::SeqCst)) {
            log::error!("The \"beforeDevCommand\" terminated with a non-zero status code.");
            exit(status.code().unwrap_or(1));
          }
        });

        let _ = ctrlc::set_handler(move || {
          kill_before_dev_process();
          exit(130);
        });
      }
    }
  }

  if options.runner.is_none() {
    options.runner = config.build.runner.clone();
  }

  let mut dev_url = config.build.dev_url.clone();
  let frontend_dist = config.build.frontend_dist.clone();
  if !options.no_dev_server && dev_url.is_none() {
    if let Some(FrontendDist::Directory(path)) = &frontend_dist {
      if path.exists() {
        let path = path
          .canonicalize()
          .fs_context("failed to canonicalize path", path.to_path_buf())?;

        let ip = options.host.unwrap_or_else(|| Ipv4Addr::LOCALHOST.into());

        let server_url = builtin_dev_server::start(path, ip, options.port)
          .context("failed to start builtin dev server")?;
        let server_url = format!("http://{server_url}");
        dev_url = Some(server_url.parse().unwrap());

        options.config.push(crate::ConfigValue(serde_json::json!({
          "build": {
            "devUrl": server_url
          }
        })));

        reload_config(
          config,
          &options.config.iter().map(|c| &c.0).collect::<Vec<_>>(),
          dirs.tauri,
        )?;
      }
    }
  }

  if !options.no_dev_server_wait {
    if let Some(url) = dev_url {
      let host = url
        .host()
        .with_context(|| format!("no host name in the dev URL `{url}`"))?;
      let port = url
        .port_or_known_default()
        .with_context(|| format!("no port number in the dev URL `{url}`"))?;
      let addrs;
      let addr;
      let addrs = match host {
        url::Host::Domain(domain) => {
          use std::net::ToSocketAddrs;
          addrs = (domain, port)
            .to_socket_addrs()
            .with_context(|| format!("failed to resolve the dev URL host `{domain}`"))?;
          addrs.as_slice()
        }
        url::Host::Ipv4(ip) => {
          addr = (ip, port).into();
          std::slice::from_ref(&addr)
        }
        url::Host::Ipv6(ip) => {
          addr = (ip, port).into();
          std::slice::from_ref(&addr)
        }
      };
      let mut i = 0;
      let sleep_interval = std::time::Duration::from_secs(2);
      let timeout_duration = std::time::Duration::from_secs(1);
      let max_attempts = 90;
      'waiting: loop {
        for addr in addrs.iter() {
          if std::net::TcpStream::connect_timeout(addr, timeout_duration).is_ok() {
            break 'waiting;
          }
        }

        if i % 3 == 1 {
          log::warn!("Waiting for your frontend dev server to start on {url}...",);
        }
        i += 1;
        if i == max_attempts {
          log::error!(
            "Could not connect to `{url}` after {}s. Please make sure that is the URL to your dev server.",
            i * sleep_interval.as_secs()
          );
          exit(1);
        }
        std::thread::sleep(sleep_interval);
      }
    }
  }

  if options.additional_watch_folders.is_empty() {
    options
      .additional_watch_folders
      .extend(config.build.additional_watch_folders.clone());
  }

  Ok(())
}

pub fn on_app_exit(code: Option<i32>, reason: ExitReason, exit_on_panic: bool, no_watch: bool) {
  if no_watch
    || (!matches!(reason, ExitReason::TriggeredKill)
      && (exit_on_panic || matches!(reason, ExitReason::NormalExit)))
  {
    kill_before_dev_process();
    exit(code.unwrap_or(0));
  }
}

pub fn kill_before_dev_process() {
  if let Some(child) = BEFORE_DEV.get() {
    // swap so only the first caller (e.g. the Ctrl+C handler or `on_app_exit`) kills the process
    if KILL_BEFORE_DEV_FLAG.swap(true, Ordering::SeqCst) {
      return;
    }
    #[cfg(windows)]
    {
      if let Some(job) = BEFORE_DEV_JOB.get() {
        job.terminate();
      } else {
        let powershell_path = std::env::var("SYSTEMROOT").map_or_else(
          |_| "powershell.exe".to_string(),
          |p| format!("{p}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
        );
        let _ = Command::new(powershell_path)
          .arg("-NoProfile")
          .arg("-Command")
          .arg(format!("function Kill-Tree {{ Param([int]$ppid); Get-CimInstance Win32_Process | Where-Object {{ $_.ParentProcessId -eq $ppid }} | ForEach-Object {{ Kill-Tree $_.ProcessId }}; Stop-Process -Id $ppid -ErrorAction SilentlyContinue }}; Kill-Tree {}", child.id()))
          .status();
      }
    }
    #[cfg(unix)]
    {
      use std::io::Write;
      let mut kill_children_script_path = std::env::temp_dir();
      kill_children_script_path.push("tauri-stop-dev-processes.sh");

      if !kill_children_script_path.exists() {
        if let Ok(mut file) = std::fs::File::create(&kill_children_script_path) {
          use std::os::unix::fs::PermissionsExt;
          let _ = file.write_all(KILL_CHILDREN_SCRIPT);
          let mut permissions = file.metadata().unwrap().permissions();
          permissions.set_mode(0o770);
          let _ = file.set_permissions(permissions);
        }
      }
      let _ = Command::new(&kill_children_script_path)
        .arg(child.id().to_string())
        .output();
    }
    let _ = child.kill();
  }
}

#[cfg(all(test, windows))]
mod tests {
  use super::{BEFORE_DEV, BEFORE_DEV_JOB, BeforeDevJob, SharedChild, kill_before_dev_process};
  use std::{process::Command, sync::mpsc, time::Duration};

  // Regression test for #16707: `kill_before_dev_process` must terminate the
  // `beforeDevCommand` tree through the job object instead of walking
  // `Win32_Process` by parent PID, which could reach unrelated processes when
  // a PID had been reused (e.g. a dead boot-time `smss.exe` PID).
  #[test]
  fn kill_before_dev_process_terminates_tree_via_job_object() {
    let mut command = Command::new("cmd");
    command
      .arg("/S")
      .arg("/C")
      .arg("ping -n 60 127.0.0.1 > nul");
    let child = SharedChild::spawn(&mut command).expect("failed to spawn beforeDevCommand");

    let job = BeforeDevJob::new(child.id()).expect("failed to create job object");
    let _ = BEFORE_DEV_JOB.set(job);
    let before_dev = BEFORE_DEV.get_or_init(|| child);

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
      let _ = before_dev.wait();
      let _ = tx.send(());
    });

    kill_before_dev_process();

    // `ping -n 60` would keep the tree alive for ~60s if only the root process
    // were killed or if the kill walked into unrelated processes instead.
    assert!(
      rx.recv_timeout(Duration::from_secs(30)).is_ok(),
      "beforeDevCommand tree survived kill_before_dev_process"
    );
  }
}
