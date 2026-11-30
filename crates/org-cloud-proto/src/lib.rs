//! Versioned HQ-to-Cloud wire types and language-neutral artifacts.

#![forbid(unsafe_code)]

mod shapes;
mod wire_value;

pub use shapes::*;
pub use wire_value::*;

use serde::de::DeserializeOwned;

/// Version of the signed HQ API.
pub const API_VERSION: u8 = 1;
pub const SCHEMA_JSON: &str = include_str!("../schemas/v1/hq-linking.schema.json");
pub const ROUTES_JSON: &str = include_str!("../schemas/v1/routes.json");
pub const MAX_SIGNATURE_SKEW_SECONDS: u64 = 300;
pub const REGISTRATION_PROOF_DOMAIN: &[u8] = b"agentic-org/relay-registration/v1";

/// The input does not match the expected v1 wire shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidJson;

impl std::fmt::Display for InvalidJson {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("invalid HQ linking JSON")
    }
}

impl std::error::Error for InvalidJson {}

mod sealed {
    pub trait Sealed {}
}

/// A top-level JSON body or parameter object defined by the public v1 contract.
pub trait WireMessage: DeserializeOwned + sealed::Sealed {}

macro_rules! wire_messages {
    ($($message:ty),* $(,)?) => {$(
        impl sealed::Sealed for $message {}
        impl WireMessage for $message {}
    )*};
}

wire_messages!(
    AuthorizeQuery,
    CallbackQuery,
    DevicePollRequest,
    DeviceStartRequest,
    DeviceStartResponse,
    EndpointPath,
    ErrorEnvelope,
    HqStatus,
    LinkCompleted,
    ParRequest,
    ParResponse,
    RegisterEndpoint,
    RelinkPending,
    RotateRequest,
    RotateResponse,
    TokenRequest,
);

/// Decode directly from the wire bytes, before an intermediate JSON map can
/// lose duplicate keys. Returned errors omit input data.
pub fn decode_json<T: WireMessage>(bytes: &[u8]) -> Result<T, InvalidJson> {
    serde_json::from_slice(bytes).map_err(|_| InvalidJson)
}
