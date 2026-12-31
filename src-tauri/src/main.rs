#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod backend;

use backend::Backend;
use tauri::webview::NewWindowResponse;
use tauri::{Manager, RunEvent, Url, WebviewWindowBuilder};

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
        .invoke_handler(backend::handler())
        .setup(|app| {
            backend::start(app.handle().clone())?;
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
    app.run(|app, event| {
        if let RunEvent::Exit = event {
            app.state::<Backend>().stop();
        }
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
