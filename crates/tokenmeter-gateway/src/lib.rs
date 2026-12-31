//! Opt-in loopback gateway for Ollama and LM Studio. A client chooses to send a
//! request through it. The gateway forwards the request to one approved local
//! runtime, returns the response as it arrives and reads only token counters,
//! durations and the model name. Prompt and response text is never retained.
mod observe;
mod record;
mod server;
#[cfg(feature = "shared")]
mod shared;

pub use observe::ModelName;
pub use record::{ADAPTER_VERSION, ObservedRequest, store_requests};
pub use server::{
    AccessToken, Gateway, GatewayConfig, GatewayError, GatewayStatus, MAX_REQUEST_BYTES,
};
#[cfg(feature = "shared")]
pub use shared::{People, SharedConfig};
