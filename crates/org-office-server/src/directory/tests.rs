use super::*;
use org_office::TestOffice;

#[test]
fn members_resolve_by_id_handle_and_owner_from_the_office_projection() {
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let snapshot = office.org_snapshot().unwrap();
    let directory = OfficeDirectory::of(Arc::clone(&office));
    let owner = snapshot.members.iter().find(|m| m.owner).unwrap();
    for address in [owner.id.as_str(), "owner", " OWNER "] {
        let (found, position) = directory.resolve_member(address).unwrap().unwrap();
        assert_eq!(found.id, owner.id, "{address}");
        assert_eq!(position, snapshot.position);
    }
    assert!(directory.resolve_member("nobody-here").unwrap().is_none());
}

#[test]
fn an_ambiguous_handle_or_an_unreadable_projection_fails_closed() {
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let mut snapshot = office.org_snapshot().unwrap();
    let mut twin = snapshot.members.iter().find(|m| m.owner).unwrap().clone();
    twin.id = "01900000-0000-7000-8000-0000000000ff".into();
    snapshot.members.push(twin);
    let directory = OfficeDirectory::new(Box::new(move || Ok(snapshot.clone())));
    assert!(directory.resolve_member("owner").is_err());
    let failing = OfficeDirectory::new(Box::new(|| {
        Err(org_office::OfficeError::Storage("disk".into()))
    }));
    assert!(failing.resolve_member("owner").is_err());
}

#[test]
fn plain_mailbox_send_resolves_only_an_actual_explicit_handle() {
    use org_mailbox::testkit::fixture::{
        members, msg_id, ManualClock, ADA_ID, INCARNATION, NOW_MS, OFFICE_ID, REMY_ID,
    };
    use org_mailbox::testkit::InMemoryStore;
    use org_mailbox::{Mailbox, MailboxError, MessageStore, NoMessageEvents, OfficeIdentity};
    use org_proto::msg::MsgSendParams;

    let office = Office::for_test(TestOffice::default());
    let mut snapshot = office.org_snapshot().unwrap();
    snapshot.members = members();
    let directory = Arc::new(OfficeDirectory::new(Box::new(move || Ok(snapshot.clone()))));
    let store = Arc::new(InMemoryStore::new());
    let mailbox = Mailbox::new(
        store.clone(),
        directory,
        OfficeIdentity {
            office_id: OFFICE_ID.into(),
            incarnation: INCARNATION.into(),
            is_hq: true,
        },
        Arc::new(ManualClock::new(NOW_MS)),
        Arc::new(NoMessageEvents),
    );
    let send = |number, target: &str| {
        mailbox.send(
            ADA_ID,
            MsgSendParams {
                id: msg_id(number),
                to: target.into(),
                kind: "msg".into(),
                priority: None,
                subject: None,
                body: "Dogfood handle fixture".into(),
                meta: Default::default(),
                reply_to: None,
                attachment_ids: Vec::new(),
            },
        )
    };
    for (number, target) in [(1, REMY_ID), (2, "@ReMy")] {
        let result = send(number, target).unwrap();
        let stored = store.get_message(&result.id).unwrap().unwrap();
        assert_eq!(stored.message.header.to_member_id, REMY_ID);
    }
    for (number, target) in [(3, "@pat"), (4, "@owner"), (5, "@office")] {
        assert!(matches!(
            send(number, target),
            Err(MailboxError::UnknownRecipient)
        ));
    }
}
