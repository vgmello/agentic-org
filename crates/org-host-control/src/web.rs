//! The gateway's side of its rendezvous (X-02 §2, §5.1, §5.4): the lines on its launch pipe and on
//! the rendezvous connection before the control connection starts. Lines are JSON with `"v"`,
//! this contract's [`crate::API_VERSION`].
//!
//! The order: the host spawns the gateway suspended, checks its image, creates the rendezvous and
//! writes [`WebFirstLine`] on its stdin. The gateway applies its sandbox, connects, and sends
//! [`WebReadyForSecrets`]. After its post-accept and sandbox checks the host sends one
//! [`WebHandoff`] line, then one `sendmsg` carrying a 1-byte marker (`host.sock`'s,
//! [`crate::ops::HOST_SOCK_MARKER`]: this framing follows its rule) and exactly the two
//! descriptors it names: the transfer socket, then the browser listener. The same connection then
//! becomes the control connection. Transfer-socket records are `org-office-launch`'s
//! `TransferRecord`.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::API_VERSION;

/// The gateway's first stdin line: non-secret. `Clone`, which no secret type is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebFirstLine {
    /// The absolute path of the per-spawn rendezvous socket, the only path the gateway's sandbox
    /// lets it connect to.
    pub rendezvous: String,
    pub instance_id: String,
    /// Exact protected release pin. Missing only in explicit debug-build development
    /// fixtures; production requires it before preload or secret handoff.
    pub release: Option<WebRelease>,
}

/// Non-secret startup binding, independently checked against the web process's
/// build-pinned publisher signature. This value alone confers no authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebRelease {
    pub release_id: String,
    pub manifest_sha256: String,
    pub sequence: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseWire {
    version: u32,
    release_id: String,
    manifest_sha256: String,
    sequence: u64,
}
impl Serialize for WebRelease {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        ReleaseWire {
            version: 1,
            release_id: self.release_id.clone(),
            manifest_sha256: self.manifest_sha256.clone(),
            sequence: self.sequence,
        }
        .serialize(s)
    }
}
impl<'de> Deserialize<'de> for WebRelease {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let w = ReleaseWire::deserialize(d)?;
        let id = w.release_id.as_bytes();
        if w.version != 1
            || id.is_empty()
            || id.len() > 96
            || !id[0].is_ascii_alphanumeric()
            || !id
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            || w.sequence == 0
            || w.manifest_sha256.len() != 64
            || !w
                .manifest_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(serde::de::Error::custom(
                "invalid web process release binding",
            ));
        }
        Ok(Self {
            release_id: w.release_id,
            manifest_sha256: w.manifest_sha256,
            sequence: w.sequence,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FirstLineWire<T> {
    v: u32,
    rendezvous: T,
    instance_id: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release: Option<WebRelease>,
}

impl Serialize for WebFirstLine {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        FirstLineWire {
            v: API_VERSION,
            rendezvous: &self.rendezvous,
            instance_id: &self.instance_id,
            release: self.release.clone(),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for WebFirstLine {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let wire = FirstLineWire::<String>::deserialize(d)?;
        check_version::<D>(wire.v)?;
        // Instance IDs are canonical lowercase UUIDv7 text. The plain form (1 to 64 ASCII
        // letters and digits) is still read until the web gateway's own tests move to UUIDv7.
        let plain = (1..=64).contains(&wire.instance_id.len())
            && wire.instance_id.bytes().all(|b| b.is_ascii_alphanumeric());
        if !org_proto::is_uuid_v7(&wire.instance_id) && !plain {
            return Err(serde::de::Error::custom(
                "the instance id must be canonical lowercase UUIDv7 text",
            ));
        }
        if !wire.rendezvous.starts_with('/') || wire.rendezvous.contains('\0') {
            return Err(serde::de::Error::custom(
                "the rendezvous path must be absolute, without NUL",
            ));
        }
        Ok(WebFirstLine {
            rendezvous: wire.rendezvous,
            instance_id: wire.instance_id,
            release: wire.release,
        })
    }
}

fn check_version<'de, D: Deserializer<'de>>(v: u32) -> Result<(), D::Error> {
    if v == API_VERSION {
        Ok(())
    } else {
        Err(serde::de::Error::custom(
            "a gateway line of another version",
        ))
    }
}

/// The gateway's request for its secrets, its first line on the rendezvous connection:
/// `{"v": 1, "event": "ready_for_secrets"}`, with `landlock` on Linux. It is sent from the
/// gateway's only thread after its one seccomp filter is installed, before any network input, so
/// the host can trust the report as far as it trusts the image it checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebReadyForSecrets {
    /// Linux only: the Landlock domain the gateway applied. Absent on macOS.
    pub landlock: Option<LandlockStatus>,
}

/// What the gateway reports about its Landlock domain. The host requires an ABI at or above its
/// minimum and full enforcement, and kills the gateway otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandlockStatus {
    /// `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`.
    pub abi: u32,
    pub enforcement: LandlockEnforcement,
}

/// How fully the ruleset is enforced (the `landlock` crate's `RulesetStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandlockEnforcement {
    FullyEnforced,
    PartiallyEnforced,
    NotEnforced,
}

const READY_FOR_SECRETS: &str = "ready_for_secrets";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadyWire<E> {
    v: u32,
    event: E,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    landlock: Option<LandlockStatus>,
}

impl Serialize for WebReadyForSecrets {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        ReadyWire {
            v: API_VERSION,
            event: READY_FOR_SECRETS,
            landlock: self.landlock,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for WebReadyForSecrets {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let wire = ReadyWire::<String>::deserialize(d)?;
        check_version::<D>(wire.v)?;
        if wire.event != READY_FOR_SECRETS {
            return Err(serde::de::Error::custom("not ready_for_secrets"));
        }
        Ok(WebReadyForSecrets {
            landlock: wire.landlock,
        })
    }
}

/// A descriptor named by the [`WebHandoff`], in the order they arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebFd {
    /// The gateway's end of its transfer socket (receive-only: the host shut down its write side).
    Transfer,
    /// The primary TCP browser listener the host bound from the instance configuration.
    Listener,
    /// The primary local-router browser ingress listener (`<run>/web-ingress.sock`, `0600`)
    /// fronted by the shared machine-wide local HTTPS router (`ADR-0047`).
    LocalIngress,
    /// Optional confined legacy Tier-1 redirect listener (`127.0.0.1:<port>` -> `302` HTTPS).
    LegacyRedirect,
}

/// The host's answer to [`WebReadyForSecrets`]: names the descriptors the following `sendmsg`
/// carries, in order (`["transfer", "listener" | "local_ingress", ...]`), with an optional
/// confined legacy Tier-1 redirect listener appended last. Carries no key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WebHandoff {
    pub local_ingress: bool,
    pub legacy_redirect: bool,
}

impl WebHandoff {
    /// Minimal handoff with only the transfer socket and primary TCP browser listener.
    pub const fn basic() -> Self {
        Self {
            local_ingress: false,
            legacy_redirect: false,
        }
    }

    /// Handoff for a `LocalRouterUnix` HQ listener with optional legacy Tier-1 redirect socket.
    pub const fn local_router(legacy_redirect: bool) -> Self {
        Self {
            local_ingress: true,
            legacy_redirect,
        }
    }

    /// The descriptors this handoff names, in exact `SCM_RIGHTS` arrival order.
    pub fn fds(&self) -> Vec<WebFd> {
        let mut fds = Vec::with_capacity(3);
        fds.push(WebFd::Transfer);
        if self.local_ingress {
            fds.push(WebFd::LocalIngress);
        } else {
            fds.push(WebFd::Listener);
        }
        if self.legacy_redirect {
            fds.push(WebFd::LegacyRedirect);
        }
        fds
    }
}

/// The required prefix descriptors every standard TCP [`WebHandoff`] names, in order.
pub const WEB_HANDOFF_FDS: [WebFd; 2] = [WebFd::Transfer, WebFd::Listener];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HandoffWire {
    v: u32,
    fds: Vec<WebFd>,
}

impl Serialize for WebHandoff {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        HandoffWire {
            v: API_VERSION,
            fds: self.fds(),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for WebHandoff {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let wire = HandoffWire::deserialize(d)?;
        check_version::<D>(wire.v)?;
        let (local_ingress, legacy_redirect) = match wire.fds.as_slice() {
            [WebFd::Transfer, WebFd::Listener] => (false, false),
            [WebFd::Transfer, WebFd::Listener, WebFd::LegacyRedirect] => (false, true),
            [WebFd::Transfer, WebFd::LocalIngress] => (true, false),
            [WebFd::Transfer, WebFd::LocalIngress, WebFd::LegacyRedirect] => (true, true),
            _ => {
                return Err(serde::de::Error::custom(
                    "the gateway handoff must name transfer, listener or local_ingress, and optional legacy_redirect in order",
                ));
            }
        };
        Ok(WebHandoff {
            local_ingress,
            legacy_redirect,
        })
    }
}

#[cfg(test)]
mod release_tests;
