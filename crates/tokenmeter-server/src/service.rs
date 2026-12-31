//! The program as a Windows service, as the installer registers it. Windows
//! starts it, asks it to stop, and shows its state.
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};

/// The installer registers the same name.
const NAME: &str = "TokenMeterServer";
/// Longer than the server needs to start, or to save its counts.
const PATIENCE: Duration = Duration::from_secs(30);

define_windows_service!(entry, service);

/// Wait until Windows has stopped the service. False if not Windows but a person
/// started the program this way.
pub fn run() -> bool {
    service_dispatcher::start(NAME, entry).is_ok()
}

fn service(_: Vec<OsString>) {
    let stop = Arc::new(Notify::new());
    let asked = stop.clone();
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            asked.notify_one();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let Ok(windows) = service_control_handler::register(NAME, handler) else {
        return;
    };
    let tell = |current_state, exit_code| {
        let running = current_state == ServiceState::Running;
        let stopped = current_state == ServiceState::Stopped;
        // Without an answer from Windows there is nobody to tell.
        let _ = windows.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state,
            controls_accepted: if running {
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
            } else {
                ServiceControlAccept::empty()
            },
            exit_code,
            checkpoint: 0,
            wait_hint: if running || stopped {
                Duration::ZERO
            } else {
                PATIENCE
            },
            process_id: None,
        });
    };
    const FINE: ServiceExitCode = ServiceExitCode::NO_ERROR;
    tell(ServiceState::StartPending, FINE);
    // The words after the name of the program: `service` and the folder.
    let folder = std::env::args_os().nth(2).unwrap_or_default();
    let ready = |_: &_, _: Option<&_>| tell(ServiceState::Running, FINE);
    let served = crate::serve(Path::new(&folder), ready, async {
        stop.notified().await;
        tell(ServiceState::StopPending, FINE);
    });
    // `tokenmeter-server run` with the same folder shows the reason.
    let result = served.map_or(ServiceExitCode::ServiceSpecific(1), |()| FINE);
    tell(ServiceState::Stopped, result);
}
