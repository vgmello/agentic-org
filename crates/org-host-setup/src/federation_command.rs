//! HQ satellite federation management and replication status CLI flows (`TASK-113`,
//! `FC-020`, `FC-024`, `FC-145`): `office invite`, `invitations`, `approve`, `decline`,
//! `cancel`, `remove`, and `sync-status` over grant-bound `host.sock` office channels.

use std::net::{IpAddr, SocketAddr};

use org_host::instance::setup::{FederationConfig, Journal};
use org_proto::federation::{
    OfficeInvitationActionParams, OfficeInvitationActionResult, OfficeInvitationApprove,
    OfficeInvitationApproveParams, OfficeInvitationApproveResult, OfficeInvitationCancel,
    OfficeInvitationCreate, OfficeInvitationCreateParams, OfficeInvitationCreateResult,
    OfficeInvitationDecline, OfficeInvitationList, OfficeInvitationListParams,
    OfficeInvitationListResult, OfficeRemove, OfficeRemoveParams, OfficeRemoveResult,
    OfficeSyncStatus, OfficeSyncStatusParams, OfficeSyncStatusResult,
};
use org_proto::Call;

use super::cli_session::CliAuth;
use super::project_command::call_office;
use super::remote_admin::RemoteAdmin;
use crate::cli_error::{office_refused, HostCliError};

/// Input for `agentic-org office invite`.
#[derive(Debug, Clone)]
pub struct OfficeInviteInput<'a> {
    pub org_id: Option<&'a str>,
    pub office_name: &'a str,
    pub hq_addresses: Vec<String>,
    pub ttl_secs: Option<u64>,
    pub existing_office_id: Option<&'a str>,
}

/// [`call_office`] on HQ, with an office refusal of `action` as an error.
fn on_hq<C: Call>(
    instance_name: Option<&str>,
    auth: &CliAuth<'_>,
    org_id: Option<&str>,
    action: &str,
    params: &C::Params,
) -> Result<C::Result, HostCliError> {
    call_office::<C>(instance_name, auth, org_id, None, true, params)?
        .map_err(|error| office_refused(action, &error))
}

/// `agentic-org office invite <office_name> --address <host:port> ...`: the invitation and
/// its one-time token (a secret the satellite takes with `--invitation-stdin`).
pub fn office_invite(
    instance_name: Option<&str>,
    auth: &CliAuth<'_>,
    input: &OfficeInviteInput<'_>,
) -> Result<OfficeInvitationCreateResult, HostCliError> {
    let office_name = input.office_name.trim();
    if office_name.is_empty() {
        return Err(HostCliError::usage("office name cannot be empty"));
    }
    let mut hq_addresses: Vec<String> = input
        .hq_addresses
        .iter()
        .map(|a| a.trim().to_owned())
        .filter(|a| !a.is_empty())
        .collect();
    if let Some(remote) = RemoteAdmin::resolve(auth)? {
        if hq_addresses.is_empty() {
            return Err(HostCliError::usage(
                "pass --address <host:port> when inviting a satellite over a remote session",
            ));
        }
        let params = OfficeInvitationCreateParams {
            office_name: office_name.to_owned(),
            hq_addresses,
            ttl_secs: input.ttl_secs,
            existing_office_id: input.existing_office_id.map(str::to_owned),
        };
        return remote.office_invite(input.org_id, &params);
    }
    if hq_addresses.is_empty() {
        hq_addresses = infer_hq_federation_addresses(instance_name)?;
    }
    let params = OfficeInvitationCreateParams {
        office_name: office_name.to_owned(),
        hq_addresses,
        ttl_secs: input.ttl_secs,
        existing_office_id: input.existing_office_id.map(str::to_owned),
    };
    on_hq::<OfficeInvitationCreate>(
        instance_name,
        auth,
        input.org_id,
        "creating office invitation",
        &params,
    )
}

/// `agentic-org office invitations [--org <org_id>]` (no check codes: those appear only on
/// the satellite).
pub fn office_invitations(
    instance_name: Option<&str>,
    auth: &CliAuth<'_>,
    org_id: Option<&str>,
) -> Result<OfficeInvitationListResult, HostCliError> {
    if let Some(remote) = RemoteAdmin::resolve(auth)? {
        return remote.office_invitations(org_id);
    }
    on_hq::<OfficeInvitationList>(
        instance_name,
        auth,
        org_id,
        "listing office invitations",
        &OfficeInvitationListParams {},
    )
}

/// `agentic-org office approve <invitation_id> --code <check_code>`
pub fn office_approve(
    instance_name: Option<&str>,
    auth: &CliAuth<'_>,
    org_id: Option<&str>,
    invitation_id: &str,
    check_code: &str,
) -> Result<OfficeInvitationApproveResult, HostCliError> {
    if let Some(remote) = RemoteAdmin::resolve(auth)? {
        return remote.office_approve(org_id, invitation_id, check_code.trim());
    }
    on_hq::<OfficeInvitationApprove>(
        instance_name,
        auth,
        org_id,
        "approving office invitation",
        &OfficeInvitationApproveParams {
            invitation_id: invitation_id.to_owned(),
            check_code: check_code.trim().to_owned(),
        },
    )
}

/// `agentic-org office decline <invitation_id>`
pub fn office_decline(
    instance_name: Option<&str>,
    auth: &CliAuth<'_>,
    org_id: Option<&str>,
    invitation_id: &str,
) -> Result<OfficeInvitationActionResult, HostCliError> {
    if let Some(remote) = RemoteAdmin::resolve(auth)? {
        return remote.office_decline(org_id, invitation_id);
    }
    on_hq::<OfficeInvitationDecline>(
        instance_name,
        auth,
        org_id,
        "declining office invitation",
        &OfficeInvitationActionParams {
            invitation_id: invitation_id.to_owned(),
        },
    )
}

/// `agentic-org office cancel <invitation_id>`
pub fn office_cancel(
    instance_name: Option<&str>,
    auth: &CliAuth<'_>,
    org_id: Option<&str>,
    invitation_id: &str,
) -> Result<OfficeInvitationActionResult, HostCliError> {
    if let Some(remote) = RemoteAdmin::resolve(auth)? {
        return remote.office_cancel(org_id, invitation_id);
    }
    on_hq::<OfficeInvitationCancel>(
        instance_name,
        auth,
        org_id,
        "cancelling office invitation",
        &OfficeInvitationActionParams {
            invitation_id: invitation_id.to_owned(),
        },
    )
}

/// `agentic-org office remove <office_id>`: the removed office and the certificate serials
/// HQ revoked.
pub fn office_remove(
    instance_name: Option<&str>,
    auth: &CliAuth<'_>,
    org_id: Option<&str>,
    office_id: &str,
) -> Result<OfficeRemoveResult, HostCliError> {
    if let Some(remote) = RemoteAdmin::resolve(auth)? {
        return remote.office_remove(org_id, office_id);
    }
    on_hq::<OfficeRemove>(
        instance_name,
        auth,
        org_id,
        "removing satellite office",
        &OfficeRemoveParams {
            office_id: office_id.to_owned(),
        },
    )
}

/// `agentic-org office sync-status [--org <org_id>] [--office <office_id>]`
pub fn office_sync_status(
    instance_name: Option<&str>,
    auth: &CliAuth<'_>,
    org_id: Option<&str>,
    office_id: Option<&str>,
) -> Result<OfficeSyncStatusResult, HostCliError> {
    if let Some(remote) = RemoteAdmin::resolve(auth)? {
        return remote.office_sync_status(org_id);
    }
    call_office::<OfficeSyncStatus>(
        instance_name,
        auth,
        org_id,
        office_id,
        false,
        &OfficeSyncStatusParams {},
    )?
    .map_err(|error| office_refused("reading office sync status", &error))
}

fn infer_hq_federation_addresses(instance_name: Option<&str>) -> Result<Vec<String>, HostCliError> {
    let paths = org_host::human::paths(instance_name)?;
    let record = Journal::snapshot(&paths.base, instance_name).ok();
    let fed = record.as_ref().and_then(|r| r.input.federation.as_ref());
    let prefer_ipv6 = fed
        .and_then(|f| f.bind.parse::<SocketAddr>().ok())
        .is_some_and(|addr| addr.is_ipv6());
    infer_addresses_from_federation(
        fed,
        crate::request::detect_primary_non_loopback_ip_for(prefer_ipv6),
    )
}

pub(crate) fn infer_addresses_from_federation(
    federation: Option<&FederationConfig>,
    primary_ip: Option<IpAddr>,
) -> Result<Vec<String>, HostCliError> {
    let Some(fed) = federation else {
        return Err(HostCliError::usage(
            "this HQ does not have satellite federation configured; pass --address <host:port> \
             or set up HQ with --accept-satellites / --federation-bind",
        ));
    };
    let bind: SocketAddr = fed.bind.parse().map_err(|_| {
        HostCliError::usage(
            "HQ federation bind address is invalid; pass --address <host:port> explicitly",
        )
    })?;
    let port = bind.port();
    if !fed.advertise.is_empty() {
        return Ok(fed
            .advertise
            .iter()
            .map(|host| format_host_port(host, port))
            .collect());
    }
    if !bind.ip().is_unspecified() {
        return Ok(vec![format_host_port(&bind.ip().to_string(), port)]);
    }
    if let Some(ip) = primary_ip {
        return Ok(vec![format_host_port(&ip.to_string(), port)]);
    }
    Err(HostCliError::usage(
        "could not infer HQ's reachable IP for federation; pass --address <host:port>",
    ))
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infer_addresses_uses_advertise_then_bind_ip_then_primary_ip() {
        let fed = FederationConfig::parse(
            "0.0.0.0:7443",
            vec!["hq.example.com".into(), "2001:db8::1".into()],
        )
        .unwrap();
        assert_eq!(
            infer_addresses_from_federation(Some(&fed), None).unwrap(),
            vec!["hq.example.com:7443", "[2001:db8::1]:7443"]
        );

        let specific = FederationConfig::parse("100.64.54.90:7443", vec![]).unwrap();
        assert_eq!(
            infer_addresses_from_federation(Some(&specific), None).unwrap(),
            vec!["100.64.54.90:7443"]
        );

        let wildcard = FederationConfig::parse("0.0.0.0:7443", vec![]).unwrap();
        let ip: IpAddr = "192.168.1.50".parse().unwrap();
        assert_eq!(
            infer_addresses_from_federation(Some(&wildcard), Some(ip)).unwrap(),
            vec!["192.168.1.50:7443"]
        );
        assert!(infer_addresses_from_federation(Some(&wildcard), None).is_err());
        assert!(infer_addresses_from_federation(None, Some(ip)).is_err());
    }
}
