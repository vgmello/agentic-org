//! `TASK-389`: a member's handle is renamed in place. The member keeps its ID; the old handle
//! stops resolving and is never given again, at rename or at hire.

use org_proto::directory::{DirectoryCard, WhoParams};
use org_proto::hiring::{
    HireProposalWire, HrHire, HrHireParams, MemberRenameHandle, MemberRenameHandleParams,
};
use org_proto::org::MemberAddPersonParams;
use org_proto::{ApiError, Call, CallError, ErrorCode, Request};

use super::{engines, Site, CREATOR, TOP_TEAM};
use org_office::rules::OrgCommand;
use org_office::Office;

const AGENT: &str = "01900000-0000-7000-8000-000000000391";
const LATER: &str = "01900000-0000-7000-8000-000000000392";

fn cmd_id(n: u32) -> String {
    let ms = org_office::organization_family::testkit::CREATION_AT.0;
    format!(
        "{:08x}-{:04x}-7000-8000-00000003{:04x}",
        (ms >> 16) as u32,
        (ms & 0xffff) as u16,
        n
    )
}

fn call<C: Call>(office: &Office, params: &C::Params) -> Result<C::Result, ApiError> {
    let req = Request::new::<C>(1, params).expect("encode request");
    let resp = office
        .dispatch_hiring_rpc(Some(CREATOR), &req)
        .expect("handled");
    match resp.into_result::<C>() {
        Ok(v) => Ok(v),
        Err(CallError::Api(err)) => Err(err),
        Err(CallError::Decode(e)) => panic!("decode result: {e}"),
    }
}

/// The one card `member` resolves to, if any.
fn card(office: &Office, member: &str) -> Option<DirectoryCard> {
    let params = WhoParams {
        member: Some(member.into()),
        ..WhoParams::default()
    };
    office.who(&params).expect("store ok").ok()?.members.pop()
}

fn rename(office: &Office, n: u32, member: &str, handle: &str) -> Result<u64, ApiError> {
    let revision = card(office, member).expect("member").revision;
    let params = MemberRenameHandleParams {
        command_id: cmd_id(n),
        member_id: member.into(),
        expected_version: revision,
        handle: handle.into(),
    };
    call::<MemberRenameHandle>(office, &params).map(|done| done.revision)
}

fn hire(office: &Office, n: u32, employee: &str, handle: &str) -> Result<(), ApiError> {
    let params = HrHireParams {
        command_id: cmd_id(n),
        request_id: format!("01900000-0000-7000-8000-0000000004{n:02}"),
        employee_id: employee.into(),
        home_team_id: TOP_TEAM.into(),
        role_id: None,
        proposal: HireProposalWire {
            name: "Agent".into(),
            handle: handle.into(),
            ..HireProposalWire::default()
        },
        reason: "test hire".into(),
    };
    call::<HrHire>(office, &params).map(|_| ())
}

fn add_person(office: &Office, n: u32, handle: &str) -> Result<Option<String>, ApiError> {
    let command = OrgCommand::MemberAddPerson(MemberAddPersonParams {
        command_id: cmd_id(n),
        name: "Ana".into(),
        handle: Some(handle.into()),
        home_team_id: Some(TOP_TEAM.into()),
        contact: None,
    });
    office
        .submit_org(CREATOR, command)
        .expect("store ok")
        .map(|done| done.id)
}

fn taken(refused: Result<impl std::fmt::Debug, ApiError>) {
    let err = refused.expect_err("a used handle is refused");
    assert_eq!(err.code, ErrorCode::AlreadyExists, "{err:?}");
}

#[test]
fn a_renamed_handle_keeps_the_member_and_is_never_given_again() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();
        hire(&office, 1, AGENT, "poc-lead").unwrap();
        let person = add_person(&office, 2, "ada").unwrap().expect("person id");

        let before = card(&office, AGENT).expect("agent card");
        let revision = rename(&office, 3, AGENT, "vega").unwrap();
        assert_eq!(revision, before.revision + 1);
        let after = card(&office, AGENT).expect("agent card");
        assert_eq!(
            (after.id.as_str(), after.handle.as_deref()),
            (AGENT, Some("vega"))
        );
        assert_eq!(card(&office, "vega").map(|c| c.id), Some(AGENT.to_owned()));
        assert!(
            card(&office, "poc-lead").is_none(),
            "the old handle resolves"
        );

        // A person is renamed too; neither the retired nor a current handle is given again.
        rename(&office, 4, &person, "ada-lovelace").unwrap();
        taken(rename(&office, 5, &person, "poc-lead"));
        taken(rename(&office, 6, &person, "vega"));
        taken(hire(&office, 7, LATER, "ada"));
        taken(add_person(&office, 8, "poc-lead"));

        // The retired handles are on record: they stay taken after a restart.
        site.killed(office);
        let office = site.open(engine).unwrap();
        taken(hire(&office, 9, LATER, "poc-lead"));
        assert_eq!(
            card(&office, AGENT).and_then(|c| c.handle).as_deref(),
            Some("vega")
        );
    }
}
