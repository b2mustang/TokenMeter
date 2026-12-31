#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod backend;
mod desktop;

use std::time::Duration;

use backend::Backend;
use desktop::{Background, tray::Tray};
use tauri::webview::NewWindowResponse;
use tauri::{Manager, RunEvent, Url, WebviewWindowBuilder};
use tokenmeter_service::Service;

fn allow_navigation(url: &Url, development: bool) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match (url.scheme(), url.host_str(), url.port()) {
        ("tauri", Some("localhost"), None) | ("http", Some("tauri.localhost"), None) => true,
        ("http", Some("127.0.0.1"), Some(1420)) => development,
        _ => false,
    }
}

// Tauri embeds one Info.plist per macOS binary, including the test executable.
fn app_context<R: tauri::Runtime>() -> tauri::Context<R> {
    tauri::generate_context!()
}

fn main() {
    let app = tauri::Builder::default()
        .manage(Backend::default())
        .manage(Background::default())
        .invoke_handler(backend::handler())
        .on_window_event(desktop::window_event)
        .setup(|app| {
            let config = backend::config(app.handle())?;
            if Service::show_running_copy(&config.data_dir, Duration::from_secs(3)) {
                // Nothing has been started here yet.
                std::process::exit(0);
            }
            // The window works without a tray icon.
            let tray = Tray::build(app.handle()).ok().flatten();
            backend::start(app.handle().clone(), config, tray)?;
            let window = app
                .config()
                .app
                .windows
                .first()
                .ok_or("missing main window")?;
            WebviewWindowBuilder::from_config(app, window)?
                .on_navigation(|url| allow_navigation(url, tauri::is_dev()))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            Ok(())
        })
        .build(app_context())
        .expect("could not start the TokenMeter desktop window");
    app.run(|app, event| match event {
        RunEvent::Exit => app.state::<Backend>().stop(),
        // The user chose the application in the Dock.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => desktop::show_window(app),
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_is_limited_to_the_application_and_dev_server() {
        for packaged in ["tauri://localhost/index.html", "http://tauri.localhost/"] {
            assert!(allow_navigation(&packaged.parse().unwrap(), false));
        }
        let dev = "http://127.0.0.1:1420/".parse().unwrap();
        assert!(allow_navigation(&dev, true));
        assert!(!allow_navigation(&dev, false));
        for blocked in [
            "https://example.invalid/",
            "file:///private",
            "http://127.0.0.1:4000",
            "http://tauri.localhost.example.invalid/",
            "tauri://user@localhost/",
        ] {
            assert!(!allow_navigation(&blocked.parse().unwrap(), true));
        }
    }
}
