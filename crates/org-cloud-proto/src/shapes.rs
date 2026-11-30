use crate::{
    wire_value::present, AccountId, CodeChallenge, CodeVerifier, EndpointId, ErrorCode, GrantId,
    HttpsUrl, InvalidWireValue, ParLifetime, PositiveSeconds, ProofSignature, RedirectUri, Seconds,
    Text, Timestamp,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    LinkedHqs,
    OfficeEndpoints,
    EnrollmentEndpoints,
    RegistrationsPerDay,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub linked_hqs: u32,
    pub office_endpoints: u32,
    pub enrollment_endpoints: u32,
    pub registrations_per_day: u32,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorFields {
    pub code: ErrorCode,
    pub message: Text,
    pub server_time: Timestamp,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub retry_after: Option<Seconds>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit: Option<Limit>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ErrorFields")]
pub struct ErrorEnvelope(ErrorFields);

impl ErrorEnvelope {
    pub fn fields(&self) -> &ErrorFields {
        &self.0
    }
}

impl TryFrom<ErrorFields> for ErrorEnvelope {
    type Error = InvalidWireValue;

    fn try_from(fields: ErrorFields) -> Result<Self, Self::Error> {
        if (fields.code.get() == "limit_reached") != fields.limit.is_some() {
            return Err(InvalidWireValue("limit error"));
        }
        if fields.code.get() == "rate_limited" && fields.retry_after.is_none() {
            return Err(InvalidWireValue("retry delay"));
        }
        Ok(Self(fields))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParRequest {
    pub hq_endpoint_id: EndpointId,
    pub redirect_uri: RedirectUri,
    pub code_challenge: CodeChallenge,
    pub state: Text,
    pub nonce: Text,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub hq_display_name: Option<Text>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParResponse {
    pub request_uri: Text,
    pub expires_in: ParLifetime,
    pub grant_id: GrantId,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizeQuery {
    pub request_uri: Text,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallbackQuery {
    pub code: Text,
    pub state: Text,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRequest {
    pub code: Text,
    pub code_verifier: CodeVerifier,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkCompleted {
    pub account_id: AccountId,
    pub email: Text,
    pub limits: Limits,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelinkStatus {
    RelinkPending,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelinkPending {
    pub status: RelinkStatus,
    pub hold_until: Timestamp,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceStartRequest {
    pub hq_endpoint_id: EndpointId,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub hq_display_name: Option<Text>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceStartResponse {
    pub device_code: Text,
    pub user_code: Text,
    pub verification_uri: HttpsUrl,
    pub verification_uri_complete: HttpsUrl,
    pub expires_in: PositiveSeconds,
    pub interval: PositiveSeconds,
    pub grant_id: GrantId,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevicePollRequest {
    pub device_code: Text,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum LinkAttempt {
    Linked {
        grant_id: GrantId,
    },
    RelinkPending {
        grant_id: GrantId,
        hold_until: Timestamp,
    },
    Transferred {
        grant_id: GrantId,
        resolved_at: Timestamp,
    },
    Cancelled {
        grant_id: GrantId,
        resolved_at: Timestamp,
    },
    LimitReached {
        grant_id: GrantId,
        resolved_at: Timestamp,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Free,
    Paid,
    Enterprise,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayStatus {
    Eligible,
    AccountDisabled,
    EndpointBlocked,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnlinkedReason {
    NotLinked,
    LinkRemoved,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviousHq {
    pub endpoint_id: EndpointId,
    pub overlap_expires_at: Timestamp,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LastRotation {
    pub from_endpoint_id: EndpointId,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedHqFields {
    pub account_id: AccountId,
    pub email: Text,
    pub linked_at: Timestamp,
    pub tier: Tier,
    pub limits: Limits,
    pub counts: Limits,
    pub relay_urls: Vec<HttpsUrl>,
    pub relay_status: RelayStatus,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub previous_hq: Option<PreviousHq>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_rotation: Option<LastRotation>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_link_attempt: Option<LinkAttempt>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "LinkedHqFields")]
pub struct LinkedHq(LinkedHqFields);

impl LinkedHq {
    pub fn fields(&self) -> &LinkedHqFields {
        &self.0
    }
}

impl TryFrom<LinkedHqFields> for LinkedHq {
    type Error = InvalidWireValue;

    fn try_from(fields: LinkedHqFields) -> Result<Self, Self::Error> {
        if fields.relay_status != RelayStatus::Eligible && !fields.relay_urls.is_empty() {
            return Err(InvalidWireValue("ineligible HQ relay list"));
        }
        Ok(Self(fields))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum HqStatus {
    Linked(Box<LinkedHq>),
    Unlinked {
        reason: UnlinkedReason,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        last_rotation: Option<LastRotation>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        last_link_attempt: Option<LinkAttempt>,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotateRequest {
    pub new_hq_endpoint_id: EndpointId,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotateResponse {
    pub hq_endpoint_id: EndpointId,
    pub previous_hq_endpoint_id: EndpointId,
    pub overlap_expires_at: Timestamp,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointPath {
    pub endpoint_id: EndpointId,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndpointKind {
    Office,
    Enrollment,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndpointState {
    Pending,
    Active,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistrationProof {
    pub hq_endpoint_id: EndpointId,
    pub signature: ProofSignature,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistrationFields {
    pub kind: EndpointKind,
    pub state: EndpointState,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub expires_at: Option<Timestamp>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub registration_proof: Option<RegistrationProof>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RegistrationFields")]
pub struct RegisterEndpoint(RegistrationFields);

impl RegisterEndpoint {
    pub fn fields(&self) -> &RegistrationFields {
        &self.0
    }
}

impl TryFrom<RegistrationFields> for RegisterEndpoint {
    type Error = InvalidWireValue;

    fn try_from(fields: RegistrationFields) -> Result<Self, Self::Error> {
        let requires_expiry =
            fields.kind == EndpointKind::Enrollment || fields.state == EndpointState::Pending;
        if fields.expires_at.is_some() != requires_expiry {
            return Err(InvalidWireValue("registration expiry"));
        }
        Ok(Self(fields))
    }
}
