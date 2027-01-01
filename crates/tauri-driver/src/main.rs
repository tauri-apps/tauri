// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Cross-platform WebDriver server for Tauri applications.
//!
//! This is a [WebDriver Intermediary Node](https://www.w3.org/TR/webdriver/#dfn-intermediary-nodes) that wraps the native WebDriver server for platforms that [Tauri](https://github.com/tauri-apps/tauri) supports. Your WebDriver client will connect to the running `tauri-driver` server, and `tauri-driver` will handle starting the native WebDriver server for you behind the scenes. It requires two separate ports to be used since two distinct [WebDriver Remote Ends](https://www.w3.org/TR/webdriver/#dfn-remote-ends) run.

#![doc(
  html_logo_url = "https://github.com/tauri-apps/tauri/raw/dev/.github/icon.png",
  html_favicon_url = "https://github.com/tauri-apps/tauri/raw/dev/.github/icon.png"
)]

#[cfg(any(target_os = "linux", windows))]
mod cli;
#[cfg(any(target_os = "linux", windows))]
mod server;
#[cfg(any(target_os = "linux", windows))]
mod webdriver;

#[cfg(any(target_os = "linux", windows))]
use std::{
  net::TcpStream,
  process::Child,
  time::{Duration, Instant},
};

/// How long to wait for the native WebDriver to start accepting connections.
#[cfg(any(target_os = "linux", windows))]
const DRIVER_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

/// How often to retry connecting to the native WebDriver while it starts up.
#[cfg(any(target_os = "linux", windows))]
const DRIVER_CONNECT_RETRY_INTERVAL: Duration = Duration::from_millis(50);

#[cfg(not(any(target_os = "linux", windows)))]
fn main() {
  println!("tauri-driver is not supported on this platform");
  std::process::exit(1);
}

#[cfg(any(target_os = "linux", windows))]
fn main() {
  let args = pico_args::Arguments::from_env().into();

  #[cfg(windows)]
  let _job_handle = {
    let job = win32job::Job::create().unwrap();
    let mut info = job.query_extended_limit_info().unwrap();
    info.limit_kill_on_job_close();
    job.set_extended_limit_info(&info).unwrap();
    job.assign_current_process().unwrap();
    job
  };

  // start the native webdriver on the port specified in args
  let mut driver = webdriver::native(&args);
  let mut driver = driver
    .spawn()
    .expect("error while running native webdriver");

  // wait until the native webdriver is accepting connections before starting our
  // intermediary server, otherwise clients may connect and send requests while
  // the native webdriver is not ready to serve them yet.
  let native_address = format!("{}:{}", args.native_host, args.native_port);
  if let Err(e) = wait_for_server(&native_address, Some(&mut driver), DRIVER_STARTUP_TIMEOUT) {
    eprintln!("error while waiting for native webdriver: {e}");
    std::process::exit(1);
  }

  // start our webdriver intermediary node
  if let Err(e) = server::run(args, driver) {
    eprintln!("error while running server: {e}");
    std::process::exit(1);
  }
}

/// Wait until the native WebDriver is accepting connections on `addr`.
///
/// When `driver` is given, stop waiting early if the process exits. Fails when
/// the native WebDriver is not ready before `timeout` elapses.
#[cfg(any(target_os = "linux", windows))]
fn wait_for_server(
  addr: &str,
  mut driver: Option<&mut Child>,
  timeout: Duration,
) -> anyhow::Result<()> {
  let start = Instant::now();
  loop {
    match TcpStream::connect(addr) {
      Ok(_) => return Ok(()),
      Err(error) => {
        if let Some(child) = driver.as_mut() {
          if let Some(status) = child.try_wait()? {
            anyhow::bail!(
              "native webdriver exited before accepting connections on {addr}: {status}"
            );
          }
        }

        if start.elapsed() >= timeout {
          if let Some(child) = driver.as_mut() {
            let _ = child.kill();
          }
          anyhow::bail!("timed out waiting for native webdriver to listen on {addr}: {error}");
        }
      }
    }

    std::thread::sleep(DRIVER_CONNECT_RETRY_INTERVAL);
  }
}

#[cfg(all(test, any(target_os = "linux", windows)))]
mod tests {
  use super::*;
  use std::{net::TcpListener, process::Command, thread};

  fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
      .unwrap()
      .local_addr()
      .unwrap()
      .port()
  }

  #[test]
  fn wait_for_server_waits_until_listener_is_ready() {
    let port = free_port();
    let listener = thread::spawn(move || {
      thread::sleep(Duration::from_millis(100));
      TcpListener::bind(("127.0.0.1", port)).unwrap()
    });

    wait_for_server(&format!("127.0.0.1:{port}"), None, Duration::from_secs(5)).unwrap();
    drop(listener.join().unwrap());
  }

  #[test]
  fn wait_for_server_times_out_when_port_is_not_listening() {
    let port = free_port();

    let start = Instant::now();
    let error = wait_for_server(
      &format!("127.0.0.1:{port}"),
      None,
      Duration::from_millis(200),
    )
    .unwrap_err();
    assert!(
      start.elapsed() >= Duration::from_millis(200),
      "returned before timeout elapsed: {error}"
    );
    assert!(error.to_string().contains("timed out"), "{error}");
  }

  #[test]
  fn wait_for_server_reports_early_driver_exit() {
    let port = free_port();
    let mut child = Command::new(std::env::current_exe().unwrap())
      .arg("--help")
      .spawn()
      .unwrap();

    let start = Instant::now();
    let error = wait_for_server(
      &format!("127.0.0.1:{port}"),
      Some(&mut child),
      Duration::from_secs(10),
    )
    .unwrap_err();
    assert!(
      start.elapsed() < Duration::from_secs(5),
      "waited for the timeout instead of detecting the exited driver: {error}"
    );
    assert!(error.to_string().contains("exited"), "{error}");
    let _ = child.wait();
  }
}
