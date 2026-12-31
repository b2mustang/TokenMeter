//! Headless TokenMeter contracts and local metadata storage.

pub mod energy;
pub mod log_import;
pub mod quota;
pub mod storage;
pub mod usage;
pub mod usage_store;

use serde::Serialize;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderStatus {
    NotConfigured,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub app_name: &'static str,
    pub version: &'static str,
    pub build_target: &'static str,
    pub provider_status: ProviderStatus,
}

pub fn foundation_status(version: &'static str, build_target: &'static str) -> AppStatus {
    AppStatus {
        app_name: "TokenMeter",
        version,
        build_target,
        provider_status: ProviderStatus::NotConfigured,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reports_build_metadata_and_no_configured_provider() {
        let status = foundation_status("0.0.0-test", "synthetic-target");
        assert_eq!(status.app_name, "TokenMeter");
        assert_eq!(status.version, "0.0.0-test");
        assert_eq!(status.build_target, "synthetic-target");
        assert_eq!(status.provider_status, ProviderStatus::NotConfigured);
    }

    #[test]
    fn wire_contract_contains_only_the_public_status_fields() {
        let status = foundation_status("0.0.0-test", "synthetic-target");
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            json!({
                "appName": "TokenMeter",
                "version": "0.0.0-test",
                "buildTarget": "synthetic-target",
                "providerStatus": "notConfigured"
            })
        );
    }
}
