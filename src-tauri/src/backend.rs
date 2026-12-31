//! The commands of the main window. Each passes typed values to the collection
//! service and returns a sanitized view. All of them run off the window thread.
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use tauri::ipc::Invoke;
use tauri::{AppHandle, Manager, Runtime, State, WebviewWindow};
use tokenmeter_core::{AppStatus, foundation_status};
use tokenmeter_service::{
    CodexSearch, CompanyView, Config, EnergyView, ExportFormat, OsSecrets, Overview, Preferences,
    RateInput, RateView, ReportingView, Service, ServiceError, SourceName, TaskView, UsageView,
};
use uuid::Uuid;

use crate::desktop::{self, Background, tray::Tray};

/// Empty until the service has read the user's choices.
#[derive(Default)]
pub struct Backend(OnceLock<Service>);

impl Backend {
    pub fn service(&self) -> Result<&Service, ServiceError> {
        self.0.get().ok_or(ServiceError::NotRunning)
    }

    pub fn stop(&self) {
        if let Some(service) = self.0.get() {
            service.stop();
        }
    }
}

/// A folder that a tool lets the user move with an environment variable.
fn tool_home(variable: &str, home: Option<&Path>, default: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home.map(|home| home.join(default)))
}

pub fn config<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Config> {
    let paths = app.path();
    let home = paths.home_dir().ok();
    let helper = std::env::current_exe().ok().and_then(|exe| {
        let name = format!("tokenmeter-claude{}", std::env::consts::EXE_SUFFIX);
        exe.parent().map(|folder| folder.join(name))
    });
    Ok(Config {
        // The web view keeps its own files beside this folder.
        data_dir: paths.app_local_data_dir()?.join("data"),
        claude_home: tool_home("CLAUDE_CONFIG_DIR", home.as_deref(), ".claude"),
        codex_home: tool_home("CODEX_HOME", home.as_deref(), ".codex"),
        ollama_port: 11434,
        lm_studio_port: 1234,
        quota_helper: helper.filter(|path| path.is_file()),
        codex: CodexSearch::from_environment(home.as_deref()),
        export_dir: paths.download_dir().ok(),
    })
}

/// Start in the background, because the credential store may ask the user to
/// unlock it before it answers.
pub fn start<R: Runtime>(
    app: AppHandle<R>,
    config: Config,
    tray: Option<Tray<R>>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("tokenmeter-start".into())
        .spawn(move || {
            let service = Service::start(config, Arc::new(OsSecrets));
            let backend = app.state::<Backend>();
            let _ = backend.0.set(service);
            if let Ok(service) = backend.service() {
                desktop::watch(&app, service, tray);
            }
        })?;
    Ok(())
}

#[tauri::command]
fn get_app_status() -> AppStatus {
    foundation_status(env!("CARGO_PKG_VERSION"), env!("TAURI_ENV_TARGET_TRIPLE"))
}

#[tauri::command(async)]
fn get_overview(backend: State<'_, Backend>) -> Result<Overview, ServiceError> {
    Ok(backend.service()?.overview())
}

#[tauri::command(async)]
fn set_source_enabled(
    backend: State<'_, Backend>,
    source: SourceName,
    enabled: bool,
) -> Result<(), ServiceError> {
    backend.service()?.set_enabled(source, enabled)
}

#[tauri::command(async)]
fn set_paused(backend: State<'_, Backend>, paused: bool) -> Result<(), ServiceError> {
    backend.service()?.set_paused(paused)
}

#[tauri::command(async)]
fn refresh_sources(backend: State<'_, Backend>) -> Result<(), ServiceError> {
    backend.service()?.refresh();
    Ok(())
}

#[tauri::command(async)]
fn get_gateway_token(
    backend: State<'_, Backend>,
    source: SourceName,
) -> Result<String, ServiceError> {
    backend.service()?.gateway_token(source)
}

#[tauri::command(async)]
fn get_usage(backend: State<'_, Backend>, boundaries: Vec<i64>) -> Result<UsageView, ServiceError> {
    backend.service()?.usage(&boundaries)
}

#[tauri::command(async)]
fn get_energy(
    backend: State<'_, Backend>,
    boundaries: Vec<i64>,
) -> Result<Vec<EnergyView>, ServiceError> {
    backend.service()?.energy(&boundaries)
}

#[tauri::command(async)]
fn get_rates(backend: State<'_, Backend>) -> Result<Vec<RateView>, ServiceError> {
    backend.service()?.rates()
}

#[tauri::command(async)]
fn set_rate(backend: State<'_, Backend>, rate: RateInput) -> Result<(), ServiceError> {
    backend.service()?.set_rate(&rate)
}

/// Returns the name of the new file in the user's Downloads folder.
#[tauri::command(async)]
fn export_usage(
    backend: State<'_, Backend>,
    format: ExportFormat,
    boundaries: Vec<i64>,
) -> Result<String, ServiceError> {
    backend.service()?.export(format, &boundaries)
}

#[tauri::command(async)]
fn delete_history(backend: State<'_, Backend>, source: SourceName) -> Result<usize, ServiceError> {
    backend.service()?.delete_history(source)
}

#[tauri::command(async)]
fn get_tasks(backend: State<'_, Backend>) -> Result<Vec<TaskView>, ServiceError> {
    backend.service()?.tasks()
}

/// Also continues the task that already has this name.
#[tauri::command(async)]
fn start_task(backend: State<'_, Backend>, name: String) -> Result<(), ServiceError> {
    backend.service()?.start_task(&name)
}

#[tauri::command(async)]
fn stop_task(backend: State<'_, Backend>) -> Result<(), ServiceError> {
    backend.service()?.stop_task()
}

#[tauri::command(async)]
fn delete_task(backend: State<'_, Backend>, task: Uuid) -> Result<(), ServiceError> {
    backend.service()?.delete_task(task)
}

/// Returns the name of the new file in the user's Downloads folder.
#[tauri::command(async)]
fn export_tasks(backend: State<'_, Backend>, format: ExportFormat) -> Result<String, ServiceError> {
    backend.service()?.export_tasks(format)
}

#[tauri::command(async)]
fn get_reporting(backend: State<'_, Backend>) -> Result<ReportingView, ServiceError> {
    Ok(backend.service()?.reporting())
}

/// Let the user choose the shared folder in a dialog of the system. The window
/// cannot name a folder itself. Returns false if the user cancelled.
#[tauri::command]
async fn choose_report_folder<R: Runtime>(
    window: WebviewWindow<R>,
    backend: State<'_, Backend>,
) -> Result<bool, ServiceError> {
    let service = backend.service()?;
    let Some(folder) = desktop::choose_folder(&window).await else {
        return Ok(false);
    };
    service.set_report_folder(&folder)?;
    Ok(true)
}

/// Connect to the report server that the user's code names. The code has a key,
/// so it only ever goes this way. Returns the name that belongs to it.
#[tauri::command(async)]
fn set_report_server(backend: State<'_, Backend>, code: String) -> Result<String, ServiceError> {
    backend.service()?.set_report_server(&code)
}

#[tauri::command(async)]
fn forget_report_target(backend: State<'_, Backend>) -> Result<(), ServiceError> {
    backend.service()?.forget_report_target()
}

#[tauri::command(async)]
fn set_reporting(
    backend: State<'_, Backend>,
    enabled: bool,
    name: String,
    include_tasks: bool,
) -> Result<(), ServiceError> {
    let service = backend.service()?;
    service.set_reporting(enabled, &name, include_tasks)
}

#[tauri::command(async)]
fn get_company_report(backend: State<'_, Backend>, days: i64) -> Result<CompanyView, ServiceError> {
    backend.service()?.company_report(days)
}

/// Returns the name of the new file in the user's Downloads folder.
#[tauri::command(async)]
fn export_company_report(
    backend: State<'_, Backend>,
    format: ExportFormat,
    days: i64,
) -> Result<String, ServiceError> {
    backend.service()?.export_company_report(format, days)
}

#[tauri::command(async)]
fn get_preferences(backend: State<'_, Backend>) -> Result<Preferences, ServiceError> {
    Ok(backend.service()?.preferences())
}

#[tauri::command(async)]
fn set_preferences(
    backend: State<'_, Backend>,
    background: State<'_, Background>,
    preferences: Preferences,
) -> Result<(), ServiceError> {
    let service = backend.service()?;
    service.set_preferences(&preferences)?;
    // Closing the window right after this must already follow the new choice.
    background.update(service);
    Ok(())
}

#[tauri::command(async)]
fn send_test_notification<R: Runtime>(
    app: AppHandle<R>,
    backend: State<'_, Backend>,
) -> Result<(), ServiceError> {
    backend.service()?;
    let body = "Allowance alerts will look like this.";
    desktop::notify(&app, "Test notification", body)
}

pub fn handler<R: Runtime>() -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        get_app_status,
        get_overview,
        set_source_enabled,
        set_paused,
        refresh_sources,
        get_gateway_token,
        get_usage,
        get_energy,
        get_rates,
        set_rate,
        export_usage,
        delete_history,
        get_tasks,
        start_task,
        stop_task,
        delete_task,
        export_tasks,
        get_reporting,
        choose_report_folder,
        set_report_server,
        forget_report_target,
        set_reporting,
        get_company_report,
        export_company_report,
        get_preferences,
        set_preferences,
        send_test_notification,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::sync::Mutex;
    use tauri::ipc::{CallbackFn, InvokeBody};
    use tauri::test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder};
    use tauri::webview::InvokeRequest;
    use tauri::{App, WebviewWindow, WebviewWindowBuilder};
    use tokenmeter_service::{SecretStore, SecretUnavailable};

    #[derive(Default)]
    struct FakeSecrets(Mutex<HashMap<String, String>>);
    impl SecretStore for FakeSecrets {
        fn read(&self, name: &str) -> Result<Option<String>, SecretUnavailable> {
            Ok(self.0.lock().unwrap().get(name).cloned())
        }
        fn write(&self, name: &str, value: &str) -> Result<(), SecretUnavailable> {
            self.0.lock().unwrap().insert(name.into(), value.into());
            Ok(())
        }
        fn remove(&self, name: &str) -> Result<(), SecretUnavailable> {
            self.0.lock().unwrap().remove(name);
            Ok(())
        }
    }

    const LOCAL: &str = if cfg!(windows) {
        "http://tauri.localhost"
    } else {
        "tauri://localhost"
    };

    fn app() -> App<MockRuntime> {
        mock_builder()
            .manage(Backend::default())
            .manage(Background::default())
            .invoke_handler(handler())
            .build(crate::app_context())
            .unwrap()
    }

    fn window(app: &App<MockRuntime>, label: &str) -> WebviewWindow<MockRuntime> {
        WebviewWindowBuilder::new(app, label, Default::default())
            .build()
            .unwrap()
    }

    fn call(
        window: &WebviewWindow<MockRuntime>,
        origin: &str,
        command: &str,
        arguments: Value,
    ) -> Result<Value, Value> {
        let request = InvokeRequest {
            cmd: command.into(),
            url: origin.parse().unwrap(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            body: InvokeBody::Json(arguments),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        };
        get_ipc_response(window, request).map(|body| body.deserialize().unwrap())
    }

    /// Each command with arguments that would be valid.
    fn commands() -> Vec<(&'static str, Value)> {
        let source = json!({"source": "ollama"});
        let range = json!({"boundaries": [0, 1]});
        let rate = json!({"rate": {"series": "local", "currency": "USD", "pricePerKwh": "0.1",
            "taxes": "unknown"}});
        vec![
            ("get_app_status", json!({})),
            ("get_overview", json!({})),
            (
                "set_source_enabled",
                json!({"source": "ollama", "enabled": true}),
            ),
            ("set_paused", json!({"paused": true})),
            ("refresh_sources", json!({})),
            ("get_gateway_token", source.clone()),
            ("get_usage", range.clone()),
            ("get_energy", range),
            ("get_rates", json!({})),
            ("set_rate", rate),
            (
                "export_usage",
                json!({"format": "csv", "boundaries": [0, 1]}),
            ),
            ("delete_history", source),
            ("get_tasks", json!({})),
            ("start_task", json!({"name": "Synthetic"})),
            ("stop_task", json!({})),
            (
                "delete_task",
                json!({"task": "00000000-0000-4000-8000-000000000000"}),
            ),
            ("export_tasks", json!({"format": "json"})),
            ("get_reporting", json!({})),
            ("choose_report_folder", json!({})),
            ("set_report_server", json!({"code": "tokenmeter://"})),
            ("forget_report_target", json!({})),
            (
                "set_reporting",
                json!({"enabled": true, "name": "Synthetic", "includeTasks": true}),
            ),
            ("get_company_report", json!({"days": 1})),
            ("export_company_report", json!({"days": 1, "format": "csv"})),
            ("get_preferences", json!({})),
            (
                "set_preferences",
                json!({"preferences": {"runInBackground": true, "alertPercent": 80}}),
            ),
            ("send_test_notification", json!({})),
        ]
    }

    #[test]
    fn every_command_is_available_only_to_the_local_main_window() {
        let app = app();
        let main = window(&app, "main");
        let other = window(&app, "unprivileged");
        for (command, arguments) in commands() {
            // The service has not started, which also proves that the call arrived.
            let answer = call(&main, LOCAL, command, arguments.clone());
            match command {
                "get_app_status" => assert_eq!(answer.unwrap()["appName"], "TokenMeter"),
                _ => assert_eq!(answer, Err(json!("notRunning")), "{command}"),
            }
            for (window, origin) in [(&other, LOCAL), (&main, "https://example.invalid")] {
                let refused = call(window, origin, command, arguments.clone());
                assert_ne!(refused.unwrap_err(), json!("notRunning"), "{command}");
            }
        }
    }

    #[test]
    fn the_window_drives_the_service_and_receives_fixed_error_codes() {
        let root = std::env::temp_dir().join(format!("tm-backend-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let config = Config {
            data_dir: root.join("data"),
            claude_home: Some(root.join("absent")),
            codex_home: None,
            ollama_port: 1,
            lm_studio_port: 1,
            quota_helper: None,
            codex: CodexSearch::default(),
            export_dir: Some(root.clone()),
        };
        let app = app();
        let service = Service::start(config, Arc::new(FakeSecrets::default()));
        assert!(app.state::<Backend>().0.set(service).is_ok());
        let main = window(&app, "main");
        let call = |command, arguments| super::tests::call(&main, LOCAL, command, arguments);

        let overview = call("get_overview", json!({})).unwrap();
        assert_eq!(overview["problem"], Value::Null);
        assert_eq!(overview["sources"][0]["name"], "claudeHistory");
        assert_eq!(overview["sources"][0]["state"], "off");
        let enable = |source: &str| {
            call(
                "set_source_enabled",
                json!({"source": source, "enabled": true}),
            )
        };
        assert_eq!(enable("claudeHistory"), Ok(Value::Null));
        // Neither an unknown source nor a path can be named.
        for unknown in ["cursor", "../other", "C:/Users"] {
            assert!(enable(unknown).is_err());
        }
        let token = call("get_gateway_token", json!({"source": "ollama"}));
        assert_eq!(token, Err(json!("invalidInput")));
        let range = json!({"boundaries": [0, 1000]});
        let usage = call("get_usage", range.clone()).unwrap();
        assert_eq!(usage["boundaries"], json!([0, 1000]));
        assert_eq!(usage["rows"], json!([]));
        assert!(usage["pricesCheckedOn"].is_string());
        assert_eq!(call("get_energy", range.clone()), Ok(json!([])));
        let backwards = call("get_usage", json!({"boundaries": [5, 1]}));
        assert_eq!(backwards, Err(json!("invalidInput")));

        let rate = |price: &str| {
            json!({"rate": {"series": "cloud", "currency": "EUR", "pricePerKwh": price,
                "taxes": "included", "fromMs": 1000}})
        };
        assert_eq!(call("set_rate", rate("free")), Err(json!("invalidInput")));
        assert_eq!(call("set_rate", rate("0.3")), Ok(Value::Null));
        assert_eq!(call("set_rate", rate("0.3")), Err(json!("rateOrder")));
        let rates = call("get_rates", json!({})).unwrap();
        assert_eq!(
            rates,
            json!([{"series": "cloud", "currency": "EUR", "microsPerKwh": "300000",
                "fromMs": 1000, "taxes": "included"}])
        );
        let name = call(
            "export_usage",
            json!({"format": "json", "boundaries": [0, 1000]}),
        );
        assert!(root.join(name.unwrap().as_str().unwrap()).is_file());
        let start = |name: &str| call("start_task", json!({"name": name}));
        assert_eq!(
            call("get_overview", json!({})).unwrap()["task"],
            Value::Null
        );
        assert_eq!(start("Synthetic task"), Ok(Value::Null));
        assert_eq!(start("two\nlines"), Err(json!("invalidInput")));
        let task = &call("get_overview", json!({})).unwrap()["task"];
        assert_eq!(task["name"], "Synthetic task");
        assert!(task["startedMs"].is_i64());
        assert_eq!(call("stop_task", json!({})), Ok(Value::Null));
        let tasks = call("get_tasks", json!({})).unwrap();
        assert_eq!(tasks[0]["running"], false);
        assert_eq!(tasks[0]["rows"], json!([]));
        let name = call("export_tasks", json!({"format": "csv"})).unwrap();
        assert!(root.join(name.as_str().unwrap()).is_file());
        assert!(call("delete_task", json!({"task": "../other"})).is_err());
        let deleted = call("delete_task", json!({"task": tasks[0]["id"]}));
        assert_eq!(deleted, Ok(Value::Null));
        assert_eq!(call("get_tasks", json!({})), Ok(json!([])));
        // Only the dialog can name a folder. Here it stands for the user's choice.
        let report = |enabled: bool| {
            let input = json!({"enabled": enabled, "name": "Synthetic", "includeTasks": false});
            call("set_reporting", input)
        };
        assert_eq!(report(true), Err(json!("invalidInput")));
        let server = call(
            "set_report_server",
            json!({"code": "https://server.example"}),
        );
        assert_eq!(server, Err(json!("reportCode")));
        let none = call("get_company_report", json!({"days": 7}));
        assert_eq!(none, Err(json!("invalidInput")));
        let share = root.join("share");
        std::fs::create_dir(&share).unwrap();
        let backend = app.state::<Backend>();
        let service = backend.service().unwrap();
        service.set_report_folder(&share).unwrap();
        assert_eq!(report(true), Ok(Value::Null));
        let reporting = call("get_reporting", json!({})).unwrap();
        assert_eq!(reporting["enabled"], true);
        assert_eq!(reporting["folder"], json!(share));
        let company = call("get_company_report", json!({"days": 7})).unwrap();
        assert_eq!(company["unreadable"], 0);
        assert!(company["people"].is_array());
        let input = json!({"days": 7, "format": "csv"});
        let name = call("export_company_report", input).unwrap();
        assert!(root.join(name.as_str().unwrap()).is_file());
        let forget = || call("forget_report_target", json!({}));
        assert_eq!(forget(), Err(json!("invalidInput")));
        assert_eq!(report(false), Ok(Value::Null));
        assert_eq!(forget(), Ok(Value::Null));
        let reporting = call("get_reporting", json!({})).unwrap();
        assert_eq!(reporting["folder"], Value::Null);
        assert_eq!(call("set_paused", json!({"paused": true})), Ok(Value::Null));
        assert_eq!(call("get_overview", json!({})).unwrap()["paused"], true);
        let off = json!({"runInBackground": false, "alertPercent": null, "subscriptions": [],
            "energyAssumptions": []});
        assert_eq!(call("get_preferences", json!({})), Ok(off));
        let change =
            |preferences: Value| call("set_preferences", json!({"preferences": preferences}));
        let plan = |price: &str| {
            json!({"runInBackground": true, "alertPercent": 90, "subscriptions":
                [{"name": "Synthetic", "currency": "EUR", "pricePerMonth": price}],
                "energyAssumptions": [{"model": null, "outputLow": "0.5", "outputHigh": "1",
                    "inputLow": "0", "inputHigh": "0", "source": "Synthetic"}]})
        };
        let on = plan("20.50");
        assert_eq!(change(on.clone()), Ok(Value::Null));
        assert_eq!(call("get_preferences", json!({})), Ok(on));
        let above = json!({"runInBackground": true, "alertPercent": 101});
        assert_eq!(change(above), Err(json!("invalidInput")));
        assert_eq!(change(plan("free")), Err(json!("invalidInput")));
        assert!(change(json!({"runInBackground": true, "command": "x"})).is_err());
        let deleted = call("delete_history", json!({"source": "claudeHistory"}));
        assert_eq!(deleted, Ok(json!(0)));

        app.state::<Backend>().stop();
        app.state::<Backend>().stop();
        assert_eq!(call("get_usage", range), Err(json!("notRunning")));
        // Closing the database also cleared its write-ahead log.
        assert!(!root.join("data/tokenmeter.sqlite-wal").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
