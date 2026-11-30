#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use tauri::webview::NewWindowResponse;
use tauri::{Url, WebviewWindowBuilder};
use tokenmeter_core::{AppStatus, foundation_status};

#[tauri::command]
fn get_app_status() -> AppStatus {
    foundation_status(env!("CARGO_PKG_VERSION"), env!("TAURI_ENV_TARGET_TRIPLE"))
}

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
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![get_app_status])
        .setup(|app| {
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
        .run(app_context())
        .expect("could not start the TokenMeter desktop window");
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::ipc::CallbackFn;
    use tauri::test::{INVOKE_KEY, get_ipc_response, mock_builder};
    use tauri::webview::InvokeRequest;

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

    #[test]
    fn status_ipc_is_available_only_to_the_local_main_window() {
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![get_app_status])
            .build(app_context())
            .unwrap();
        let local_origin = if cfg!(windows) {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        };
        let window = |label| {
            WebviewWindowBuilder::new(&app, label, Default::default())
                .build()
                .unwrap()
        };
        let request = |origin: &str| InvokeRequest {
            cmd: "get_app_status".into(),
            url: origin.parse().unwrap(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            body: Default::default(),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        };
        let main = window("main");
        let actual = get_ipc_response(&main, request(local_origin))
            .unwrap()
            .deserialize::<serde_json::Value>()
            .unwrap();
        assert_eq!(actual, serde_json::to_value(get_app_status()).unwrap());
        assert!(get_ipc_response(&window("unprivileged"), request(local_origin)).is_err());
        assert!(get_ipc_response(&main, request("https://example.invalid")).is_err());
    }
}
