/// Every command needs its own entry here and in `capabilities/default.json`.
const COMMANDS: &[&str] = &[
    "get_app_status",
    "get_overview",
    "set_source_enabled",
    "set_paused",
    "refresh_sources",
    "get_gateway_token",
    "get_usage",
    "get_energy",
    "get_rates",
    "set_rate",
    "export_usage",
    "delete_history",
    "get_tasks",
    "start_task",
    "stop_task",
    "delete_task",
    "export_tasks",
    "get_reporting",
    "choose_report_folder",
    "set_report_server",
    "forget_report_target",
    "set_reporting",
    "get_company_report",
    "export_company_report",
    "get_preferences",
    "set_preferences",
    "send_test_notification",
];

fn main() {
    let manifest = tauri_build::AppManifest::new().commands(COMMANDS);
    let attributes = tauri_build::Attributes::new().app_manifest(manifest);
    tauri_build::try_build(attributes).expect("could not build the desktop application manifest");
}
