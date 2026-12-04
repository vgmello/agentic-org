use crate::{
    wire_value::present, AccountId, CodeChallenge, CodeVerifier, EndpointId, ErrorCode, GrantId,
    HttpsUrl, InvalidWireValue, ParLifetime, PositiveSeconds, ProofSignature, RedirectUri, Seconds,
    Text, Timestamp,
};
use serde::{
    de::{value::MapAccessDeserializer, MapAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use std::{fmt, marker::PhantomData};

// Serde's struct decoder also accepts sequences. The v1 wire uses named
// JSON objects, including when a value appears inside an envelope.
fn deserialize_object<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Object<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an object with named fields")
        }

        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    deserializer.deserialize_map(Object(PhantomData))
}

macro_rules! wire_object {
    (pub struct $name:ident {
        $($(#[$option:meta])* pub $field:ident: $type:ty),* $(,)?
    }) => {
        #[derive(Clone, PartialEq, Eq, Serialize)]
        pub struct $name {
            $($(#[$option])* pub $field: $type),*
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Fields {
                    $($(#[$option])* $field: $type),*
                }

                let Fields { $($field),* } = deserialize_object(deserializer)?;
                Ok(Self { $($field),* })
            }
        }
    };
}

macro_rules! wire_choice {
    (pub enum $name:ident { $($variant:ident => $value:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub enum $name {
            $(#[serde(rename = $value)] $variant),+
        }

        impl TryFrom<String> for $name {
            type Error = InvalidWireValue;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                match value.as_str() {
                    $($value => Ok(Self::$variant)),+,
                    _ => Err(InvalidWireValue(stringify!($name))),
                }
            }
        }
    };
}

wire_choice! {
    pub enum Limit {
        LinkedHqs => "linked_hqs",
        OfficeEndpoints => "office_endpoints",
        EnrollmentEndpoints => "enrollment_endpoints",
        RegistrationsPerDay => "registrations_per_day",
    }
}

wire_object! {
    pub struct Limits {
        pub linked_hqs: u32,
        pub office_endpoints: u32,
        pub enrollment_endpoints: u32,
        pub registrations_per_day: u32,
    }
}

wire_object! {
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

wire_object! {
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
}

wire_object! {
    pub struct ParResponse {
        pub request_uri: Text,
        pub expires_in: ParLifetime,
        pub grant_id: GrantId,
    }
}

wire_object! {
    pub struct AuthorizeQuery {
        pub request_uri: Text,
    }
}

wire_object! {
    pub struct CallbackQuery {
        pub code: Text,
        pub state: Text,
    }
}

wire_object! {
    pub struct TokenRequest {
        pub code: Text,
        pub code_verifier: CodeVerifier,
    }
}

wire_object! {
    pub struct LinkCompleted {
        pub account_id: AccountId,
        pub email: Text,
        pub limits: Limits,
    }
}

wire_choice! {
    pub enum RelinkStatus {
        RelinkPending => "relink_pending",
    }
}

wire_object! {
    pub struct RelinkPending {
        pub status: RelinkStatus,
        pub hold_until: Timestamp,
    }
}

wire_object! {
    pub struct DeviceStartRequest {
        pub hq_endpoint_id: EndpointId,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        pub hq_display_name: Option<Text>,
    }
}

wire_object! {
    pub struct DeviceStartResponse {
        pub device_code: Text,
        pub user_code: Text,
        pub verification_uri: HttpsUrl,
        pub verification_uri_complete: HttpsUrl,
        pub expires_in: PositiveSeconds,
        pub interval: PositiveSeconds,
        pub grant_id: GrantId,
    }
}

wire_object! {
    pub struct DevicePollRequest {
        pub device_code: Text,
    }
}

macro_rules! wire_tagged {
    (pub enum $name:ident {
        $(
            $variant:ident
                $({ $($(#[$option:meta])* $field:ident: $type:ty),+ $(,)? })?
                $(($binding:ident : $inner:ty))?
        ),+ $(,)?
    }) => {
        #[derive(Clone, PartialEq, Eq, Serialize)]
        #[serde(tag = "status", rename_all = "snake_case")]
        pub enum $name {
            $(
                $variant $({ $($(#[$option])* $field: $type),+ })? $(($inner))?
            ),+
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                #[derive(Deserialize)]
                #[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
                enum Fields {
                    $(
                        $variant $({ $($(#[$option])* $field: $type),+ })? $(($inner))?
                    ),+
                }

                Ok(match deserialize_object(deserializer)? {
                    $(
                        Fields::$variant $({ $($field),+ })? $(($binding))?
                            => Self::$variant $({ $($field),+ })? $(($binding))?
                    ),+
                })
            }
        }
    };
}

wire_tagged! {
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
}

wire_choice! {
    pub enum Tier {
        Free => "free",
        Paid => "paid",
        Enterprise => "enterprise",
    }
}

wire_choice! {
    pub enum RelayStatus {
        Eligible => "eligible",
        AccountDisabled => "account_disabled",
        EndpointBlocked => "endpoint_blocked",
    }
}

wire_choice! {
    pub enum UnlinkedReason {
        NotLinked => "not_linked",
        LinkRemoved => "link_removed",
    }
}

wire_object! {
    pub struct PreviousHq {
        pub endpoint_id: EndpointId,
        pub overlap_expires_at: Timestamp,
    }
}

wire_object! {
    pub struct LastRotation {
        pub from_endpoint_id: EndpointId,
    }
}

wire_object! {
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

wire_tagged! {
    pub enum HqStatus {
        Linked(hq: Box<LinkedHq>),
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
}

wire_object! {
    pub struct RotateRequest {
        pub new_hq_endpoint_id: EndpointId,
    }
}

wire_object! {
    pub struct RotateResponse {
        pub hq_endpoint_id: EndpointId,
        pub previous_hq_endpoint_id: EndpointId,
        pub overlap_expires_at: Timestamp,
    }
}

wire_object! {
    pub struct EndpointPath {
        pub endpoint_id: EndpointId,
    }
}

wire_choice! {
    pub enum EndpointKind {
        Office => "office",
        Enrollment => "enrollment",
    }
}

wire_choice! {
    pub enum EndpointState {
        Pending => "pending",
        Active => "active",
    }
}

wire_object! {
    pub struct RegistrationProof {
        pub hq_endpoint_id: EndpointId,
        pub signature: ProofSignature,
    }
}

wire_object! {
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
