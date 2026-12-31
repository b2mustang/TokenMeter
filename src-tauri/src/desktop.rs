//! Everything outside the window: closing it, the tray menu and notifications.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use notify_rust::Notification;
use tauri::{AppHandle, Manager, Runtime, WebviewWindow, Window, WindowEvent};
use tokenmeter_service::{AllowanceWindow, Service, ServiceError};

const TICK: Duration = Duration::from_secs(1);

/// Whether closing the window keeps TokenMeter running. The window thread reads
/// this copy, because the service can be waiting for the credential store.
#[derive(Default)]
pub struct Background(AtomicBool);

impl Background {
    pub fn update(&self, service: &Service) {
        // A copy that cannot collect would only stay behind unseen.
        let useful = service.quick_view().problem != Some(ServiceError::InUse);
        let wanted = service.preferences().run_in_background;
        self.0.store(wanted && useful, Ordering::Relaxed);
    }
}

pub fn show_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

pub fn window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event
        && window.state::<Background>().0.load(Ordering::Relaxed)
        && window.hide().is_ok()
    {
        api.prevent_close();
    }
}

/// Show the folder dialog of the system. None if the user closed it.
pub async fn choose_folder<R: Runtime>(window: &WebviewWindow<R>) -> Option<PathBuf> {
    let (sender, dialog) = tokio::sync::oneshot::channel();
    let parent = window.clone();
    // macOS and GTK allow dialogs only on the main thread. Waiting happens here.
    window
        .run_on_main_thread(move || {
            let dialog = rfd::AsyncFileDialog::new()
                .set_title("Choose the shared folder for company reports")
                .set_parent(&parent);
            let _ = sender.send(dialog.pick_folder());
        })
        .ok()?;
    let folder = dialog.await.ok()?.await?;
    Some(folder.path().to_owned())
}

/// `85% used. Resets in 2 h 10 min.`
fn alert_text(window: &AllowanceWindow, now: i64) -> String {
    let used = format!("{}% used.", window.percent());
    let Some(left) = window.reset_at_ms.map(|reset| (reset - now) / 60_000) else {
        return used;
    };
    let (days, hours, minutes) = (left / 1440, left / 60 % 24, left % 60);
    match left {
        ..1 => used,
        1..60 => format!("{used} Resets in {minutes} min."),
        60..1440 => format!("{used} Resets in {hours} h {minutes} min."),
        _ => format!("{used} Resets in {days} d {hours} h."),
    }
}

/// Ask the system to show a notification. The user's settings can still hide it,
/// and macOS does not report that.
pub fn notify<R: Runtime>(app: &AppHandle<R>, title: &str, body: &str) -> Result<(), ServiceError> {
    let mut notification = Notification::new();
    notification.summary(title).body(body).appname("TokenMeter");
    // The installer registers this name. A development build has none.
    #[cfg(windows)]
    if !tauri::is_dev() {
        notification.app_id(&app.config().identifier);
    }
    #[cfg(target_os = "macos")]
    if !tauri::is_dev() {
        // It can be set only once, so later calls fail without an effect.
        let _ = notify_rust::set_application(&app.config().identifier);
    }
    #[cfg(target_os = "linux")]
    let _ = app;
    let shown = notification.show();
    shown.map(drop).map_err(|_| ServiceError::Notification)
}

/// Pass on what the service has for the desktop, for as long as the process runs.
pub fn watch<R: Runtime>(app: &AppHandle<R>, service: &Service, mut tray: Option<tray::Tray<R>>) {
    loop {
        app.state::<Background>().update(service);
        if service.take_show_request() {
            show_window(app);
        }
        for alert in service.take_alerts() {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            let now = now.map_or(0, |now| now.as_millis() as i64);
            let _ = notify(app, &alert.title(), &alert_text(&alert, now));
        }
        if let Some(tray) = &mut tray {
            let _ = tray.update(app, &service.quick_view());
        }
        std::thread::sleep(TICK);
    }
}

/// Many Linux desktops have no place for a tray icon, and the system does not
/// say so. There the user starts TokenMeter again to see the window.
#[cfg(target_os = "linux")]
pub mod tray {
    use super::*;
    use tokenmeter_service::QuickView;

    #[allow(dead_code, reason = "there is no tray icon to create")]
    pub struct Tray<R: Runtime>(std::marker::PhantomData<fn() -> R>);

    impl<R: Runtime> Tray<R> {
        pub fn build(_: &AppHandle<R>) -> tauri::Result<Option<Self>> {
            Ok(None)
        }

        pub fn update(&mut self, _: &AppHandle<R>, _: &QuickView) -> tauri::Result<()> {
            Ok(())
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub mod tray {
    use super::*;
    use crate::backend::Backend;
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use tokenmeter_service::QuickView;

    pub struct Tray<R: Runtime> {
        icon: TrayIcon<R>,
        shown: Vec<String>,
        lines: Vec<MenuItem<R>>,
        pause: MenuItem<R>,
    }

    type Items<R> = (Menu<R>, Vec<MenuItem<R>>, MenuItem<R>);

    fn menu<R: Runtime>(app: &AppHandle<R>, texts: &[String]) -> tauri::Result<Items<R>> {
        let item =
            |id: &str, text: &str, enabled| MenuItem::with_id(app, id, text, enabled, None::<&str>);
        let menu = Menu::new(app)?;
        let mut lines = Vec::new();
        for (index, text) in texts.iter().enumerate() {
            let line = item(&format!("line-{index}"), text, false)?;
            menu.append(&line)?;
            lines.push(line);
        }
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        menu.append(&item("open", "Open TokenMeter", true)?)?;
        let pause = item("pause", "Pause collecting", false)?;
        menu.append(&pause)?;
        menu.append(&item("quit", "Quit TokenMeter", true)?)?;
        Ok((menu, lines, pause))
    }

    fn chosen<R: Runtime>(app: &AppHandle<R>, id: &str) {
        match id {
            "open" => show_window(app),
            "quit" => app.exit(0),
            "pause" => {
                let app = app.clone();
                // Never wait for the service on the thread that draws the window.
                std::thread::spawn(move || {
                    if let Ok(service) = app.state::<Backend>().service() {
                        let _ = service.set_paused(!service.quick_view().paused);
                    }
                });
            }
            _ => {}
        }
    }

    impl<R: Runtime> Tray<R> {
        /// Call this on the thread that draws the window.
        pub fn build(app: &AppHandle<R>) -> tauri::Result<Option<Self>> {
            let shown = vec!["Starting".to_owned()];
            let (menu, lines, pause) = menu(app, &shown)?;
            let mut builder = TrayIconBuilder::with_id("main")
                .tooltip("TokenMeter")
                .menu(&menu)
                .show_menu_on_left_click(cfg!(target_os = "macos"))
                .on_menu_event(|app, event| chosen(app, event.id().as_ref()))
                .on_tray_icon_event(|icon, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                        && cfg!(windows)
                    {
                        show_window(icon.app_handle());
                    }
                });
            if let Some(image) = app.default_window_icon() {
                builder = builder.icon(image.clone());
            }
            Ok(Some(Self {
                icon: builder.build(app)?,
                shown,
                lines,
                pause,
            }))
        }

        /// Change texts in place where possible, because the menu may be open.
        pub fn update(&mut self, app: &AppHandle<R>, view: &QuickView) -> tauri::Result<()> {
            let texts = texts(view);
            if texts.len() != self.shown.len() {
                let (menu, lines, pause) = menu(app, &texts)?;
                self.icon.set_menu(Some(menu))?;
                (self.lines, self.pause) = (lines, pause);
            } else {
                for ((line, old), new) in self.lines.iter().zip(&self.shown).zip(&texts) {
                    if old != new {
                        line.set_text(new)?;
                    }
                }
            }
            self.shown = texts;
            self.pause.set_enabled(view.any_enabled)?;
            self.pause.set_text(match view.paused {
                true => "Resume collecting",
                false => "Pause collecting",
            })
        }
    }

    /// The quick view, one line for each fact.
    fn texts(view: &QuickView) -> Vec<String> {
        const MAX_LINES: usize = 10;
        let mut lines = Vec::new();
        if view.problem.is_some() {
            lines.push("Not collecting. Open TokenMeter to see why.".to_owned());
        } else if !view.any_enabled {
            lines.push("Every source is off".to_owned());
        } else if view.paused {
            lines.push("Collecting is paused".to_owned());
        }
        if let Some(task) = &view.task {
            // In a menu, a single `&` marks a shortcut key.
            lines.push(format!("Task: {}", task.name.replace('&', "&&")));
        }
        for window in &view.allowances {
            let age = if window.stale { ", out of date" } else { "" };
            let line = format!("{}: {}% used{age}", window.title(), window.percent());
            lines.push(line.replace('&', "&&"));
        }
        for sensor in &view.sensors {
            let Some(power) = sensor.power_milliwatts else {
                continue;
            };
            let name = match sensor.component {
                "nvidia_board" => "NVIDIA graphics card",
                "amd_gpu_soc" => "AMD graphics chip",
                "cpu_package" => "Processor",
                _ => "Sensor",
            };
            lines.push(format!("{name}: {} W", (power + 500) / 1000));
        }
        if lines.is_empty() {
            lines.push("No readings yet".to_owned());
        }
        lines.truncate(MAX_LINES);
        lines
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tokenmeter_service::{RunningTask, SensorView, SourceName};

        #[test]
        fn the_quick_view_marks_old_readings_and_says_why_nothing_is_collected() {
            let mut view = QuickView {
                problem: None,
                paused: false,
                any_enabled: false,
                task: None,
                allowances: Vec::new(),
                sensors: Vec::new(),
            };
            assert_eq!(texts(&view), ["Every source is off"]);
            view.any_enabled = true;
            assert_eq!(texts(&view), ["No readings yet"]);
            let window = AllowanceWindow {
                source: SourceName::CodexQuota,
                limit: "synthetic".into(),
                name: Some("Code & review".into()),
                window_minutes: Some(300),
                used_scale4: 999_999,
                reset_at_ms: None,
                stale: true,
            };
            view.allowances = vec![window; 1];
            view.sensors = vec![
                SensorView {
                    component: "nvidia_board",
                    power_milliwatts: Some(21_500),
                    readable: true,
                },
                SensorView {
                    component: "cpu_package",
                    power_milliwatts: None,
                    readable: false,
                },
            ];
            view.paused = true;
            view.task = Some(RunningTask {
                name: "Fix & test".into(),
                started_ms: 0,
            });
            let expected = [
                "Collecting is paused",
                "Task: Fix && test",
                "Codex, Code && review, 5-hour window: 99% used, out of date",
                "NVIDIA graphics card: 22 W",
            ];
            assert_eq!(texts(&view), expected);
            view.problem = Some(ServiceError::SecretStore);
            assert!(texts(&view)[0].starts_with("Not collecting"));
            view.allowances = vec![view.allowances[0].clone(); 40];
            assert_eq!(texts(&view).len(), 10);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokenmeter_service::SourceName;

    #[test]
    fn an_alert_says_when_the_window_resets() {
        let text = |minutes: Option<i64>| {
            let window = AllowanceWindow {
                source: SourceName::ClaudeQuota,
                limit: "claude".into(),
                name: None,
                window_minutes: Some(300),
                used_scale4: 859_000,
                reset_at_ms: minutes.map(|m| 1_000 + m * 60_000),
                stale: false,
            };
            alert_text(&window, 1_000)
        };
        assert_eq!(text(None), "85% used.");
        assert_eq!(text(Some(0)), "85% used.");
        assert_eq!(text(Some(59)), "85% used. Resets in 59 min.");
        assert_eq!(text(Some(130)), "85% used. Resets in 2 h 10 min.");
        assert_eq!(text(Some(3 * 1440 + 125)), "85% used. Resets in 3 d 2 h.");
    }
}
