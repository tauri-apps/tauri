// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

mod cmd;
#[cfg(all(target_os = "ios", not(test)))]
mod ios_menu;
#[cfg(all(any(desktop, target_os = "ios"), not(test)))]
mod menu_plugin;
#[cfg(all(desktop, not(test)))]
mod tray;

use serde::Serialize;
use tauri::{
  App, Emitter, Listener, Runtime, WebviewUrl,
  ipc::Channel,
  webview::{PageLoadEvent, WebviewWindowBuilder},
};
#[allow(unused)]
use tauri::{Manager, RunEvent};
use tauri_plugin_sample::{PingRequest, SampleExt};

#[derive(Clone, Serialize)]
struct Reply {
  data: String,
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub struct AppMenu<R: Runtime>(pub std::sync::Mutex<Option<tauri::menu::Menu<R>>>);

#[cfg(all(any(desktop, target_os = "ios"), not(test)))]
pub struct PopupMenu<R: Runtime>(tauri::menu::Menu<R>);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  run_app(tauri::Builder::default(), |_app| {})
}

pub fn run_app<R: Runtime, F: FnOnce(&App<R>) + Send + 'static>(
  builder: tauri::Builder<R>,
  setup: F,
) {
  // WebDriver automation bridge for the `@tauri-apps/api` e2e suite (packages/api-e2e).
  // Registered as early as possible per the plugin's docs. Behind the off-by-default
  // `automation` feature, and `not(test)` so it never interferes with the mock-runtime
  // unit test below.
  #[cfg(all(desktop, feature = "automation", not(test)))]
  let builder = builder.plugin(tauri_plugin_automation::init());

  let builder = builder
    .plugin(
      tauri_plugin_log::Builder::default()
        .level(log::LevelFilter::Info)
        .build(),
    )
    .plugin(tauri_plugin_sample::init())
    .setup(move |app| {
      #[cfg(all(desktop, not(test)))]
      {
        tray::create_tray(app.handle())?;
      }

      #[cfg(all(any(desktop, target_os = "ios"), not(test)))]
      app.handle().plugin(menu_plugin::init())?;

      #[cfg(any(target_os = "macos", target_os = "ios"))]
      app.manage(AppMenu::<R>(Default::default()));

      #[cfg(all(target_os = "ios", not(test)))]
      ios_menu::create(app.handle())?;

      #[cfg(all(any(desktop, target_os = "ios"), not(test)))]
      app.manage(PopupMenu(
        tauri::menu::MenuBuilder::new(app)
          .check("check", "Tauri is awesome!")
          .text("text", "Do something")
          .native_icon("info", "About Tauri", tauri::menu::NativeIcon::Info)
          .copy()
          .build()?,
      ));

      #[allow(unused_mut)]
      let mut window_builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .disable_drag_drop_handler()
        .on_document_title_changed(|_window, title| {
          println!("document title changed: {title}");
        });

      #[cfg(all(desktop, not(test)))]
      {
        use std::sync::atomic::{AtomicU64, Ordering};

        let app_ = app.handle().clone();
        let created_window_count = AtomicU64::new(0);

        window_builder = window_builder
          .title("Tauri API Validation")
          .inner_size(1000., 800.)
          .min_inner_size(600., 400.)
          .menu(tauri::menu::Menu::default(app.handle())?)
          .on_new_window(move |url, features| {
            println!("new window requested: {url:?} {features:?}");

            let number = created_window_count.fetch_add(1, Ordering::Relaxed);

            let builder = WebviewWindowBuilder::new(
              &app_,
              format!("new-{number}"),
              tauri::WebviewUrl::External("about:blank".parse().unwrap()),
            )
            .window_features(features)
            .on_document_title_changed(|window, title| {
              window.set_title(&title).unwrap();
            })
            .title(url.as_str());

            let window = builder.build().unwrap();
            tauri::webview::NewWindowResponse::Create { window }
          });

        // Liquid Glass effects need a transparent window to show through
        #[cfg(target_os = "macos")]
        {
          window_builder = window_builder.transparent(true);
        }
      }

      let _webview = window_builder.build()?;

      let value = Some("test".to_string());
      let response = app.sample().ping(PingRequest {
        value: value.clone(),
        on_event: Channel::new(|event| {
          println!("got channel event: {event:?}");
          Ok(())
        }),
      });
      log::info!("got response: {response:?}");
      if let Ok(res) = response {
        assert_eq!(res.value, value);
      }

      setup(app);

      Ok(())
    })
    .on_page_load(|webview, payload| {
      if payload.event() == PageLoadEvent::Finished {
        let webview_ = webview.clone();
        webview.listen("js-event", move |event| {
          println!("got js-event with message '{:?}'", event.payload());
          let reply = Reply {
            data: "something else".to_string(),
          };

          webview_
            .emit("rust-event", Some(reply))
            .expect("failed to emit");
        });
      }
    });

  #[allow(unused_mut)]
  let mut app = builder
    .invoke_handler(tauri::generate_handler![
      cmd::log_operation,
      cmd::perform_request,
      cmd::echo,
      cmd::spam,
      cmd::asset_media,
    ])
    .build(tauri::tauri_build_context!())
    .expect("error while building tauri application");

  #[cfg(target_os = "macos")]
  app.set_activation_policy(tauri::ActivationPolicy::Regular);

  #[cfg(mobile)]
  let mut counter = 0;
  app.run(move |_app_handle, event| {
    match event {
      // Keep the event loop running even if all windows are closed
      // This allow us to catch tray icon events when there is no window
      // if we manually requested an exit (code is Some(_)) we will let it go through
      #[cfg(all(desktop, not(test)))]
      RunEvent::ExitRequested { api, code, .. } if code.is_none() => {
        api.prevent_exit();
      }
      #[cfg(desktop)]
      RunEvent::WindowEvent {
        event: tauri::WindowEvent::CloseRequested { api, .. },
        label,
        ..
      } => {
        println!("closing window...");
        // run the window destroy manually just for fun :)
        // usually you'd show a dialog here to ask for confirmation or whatever
        api.prevent_close();
        _app_handle
          .get_webview_window(&label)
          .unwrap()
          .destroy()
          .unwrap();
      }
      // The system requested a new scene (iOS) or activity (Android) that is not attached to any window,
      // e.g. the user opened a new app window on iPad, or relaunched the Android app while its process was still alive.
      // Windows are not re-created automatically, so the main window created in `setup` must be re-created here.
      #[cfg(target_os = "ios")]
      RunEvent::SceneRequested { .. } => {
        requested_window_builder(_app_handle, &mut counter)
          .build()
          .unwrap();
      }
      #[cfg(target_os = "android")]
      RunEvent::ActivityRequested { activity_id, .. } => {
        // attach the window to the requested activity
        requested_window_builder(_app_handle, &mut counter)
          .activity_id(activity_id)
          .build()
          .unwrap();
      }
      #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android"))]
      RunEvent::Opened { urls } => {
        println!("opened urls: {:?}", urls);
      }
      _ => (),
    }
  })
}

/// Window builder for a scene (iOS) or activity (Android) requested by the system.
#[cfg(mobile)]
fn requested_window_builder<'a, R: Runtime>(
  app: &'a tauri::AppHandle<R>,
  counter: &mut u32,
) -> WebviewWindowBuilder<'a, R, tauri::AppHandle<R>> {
  // re-create the main window if it was destroyed along with its scene or activity
  let label = if app.get_webview_window("main").is_none() {
    "main".to_string()
  } else {
    *counter += 1;
    format!("main-from-system-{counter}")
  };
  WebviewWindowBuilder::new(app, label, WebviewUrl::default())
}

#[cfg(test)]
mod tests {
  use tauri::Manager;

  #[test]
  fn run_app() {
    super::run_app(tauri::test::mock_builder(), |app| {
      let window = app.get_webview_window("main").unwrap();
      std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(1));
        window.close().unwrap();
      });
    })
  }
}
