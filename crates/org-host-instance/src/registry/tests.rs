use super::*;
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

struct Fixture {
    temporary: tempfile::TempDir,
    registry: Registry,
}

impl Fixture {
    fn new() -> Self {
        // Canonicalize only this test-owned OS temporary base, before composing owned paths.
        // The base is this system's disk-backed shared temporary directory unless the
        // environment names another disk.
        let temporary =
            {
                let base = std::env::var_os("ORG_INSTANCE_TEST_DISK_BASE")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| org_platform::dirs::testing::disk_backed_temp().unwrap());
                tempfile::tempdir_in(&base).unwrap_or_else(|error|
                panic!("disk fixture base {} unavailable: {error}; set ORG_INSTANCE_TEST_DISK_BASE",
                       base.display()))
            };
        let base = temporary.path().canonicalize().unwrap();
        let user_temp = base.join("temp");
        fs::create_dir(&user_temp).unwrap();
        fs::set_permissions(&user_temp, fs::Permissions::from_mode(0o700)).unwrap();
        let registry = Registry::open(&base.join("locator"), &user_temp).unwrap_or_else(|error|
            panic!("instance fixture needs a short disk-backed base at {}: {error}; set ORG_INSTANCE_TEST_DISK_BASE",
                   base.display()));
        Self {
            temporary,
            registry,
        }
    }

    fn base(&self) -> PathBuf {
        self.temporary.path().canonicalize().unwrap()
    }
    fn root(&self, name: &str) -> PathBuf {
        self.base().join(name)
    }
    fn locator(&self) -> PathBuf {
        self.base().join("locator").join(REGISTRY)
    }

    fn reserve(&self, name: &str) -> Instance {
        self.registry.reserve(Some(name), &self.root(name)).unwrap()
    }
}

#[test]
fn read_only_routing_verifies_binding_while_the_writer_holds_root_lock() {
    let fixture = Fixture::new();
    let instance = fixture.reserve("default");
    let before = fs::read(fixture.locator()).unwrap();
    let (id, temp) = fixture
        .registry
        .locate(None, &fixture.root("default"))
        .unwrap();
    assert_eq!(id, instance.id());
    assert_eq!(temp, instance.temp_folder());
    assert_eq!(fs::read(fixture.locator()).unwrap(), before);
    assert!(fixture
        .registry
        .reserve(None, &fixture.root("default"))
        .is_err());
    assert!(fixture
        .registry
        .locate(None, &fixture.root("different"))
        .is_err());
    fs::rename(fixture.root("default"), fixture.root("moved")).unwrap();
    fs::create_dir(fixture.root("default")).unwrap();
    fs::set_permissions(fixture.root("default"), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(fixture
        .registry
        .locate(None, &fixture.root("default"))
        .is_err());
    assert_eq!(fs::read(fixture.locator()).unwrap(), before);
}

#[test]
fn locator_writer_validates_the_same_rules_as_the_reader_before_publication() {
    for invalid in [
        "version",
        "temp-base",
        "id",
        "root",
        "temp-folder",
        "duplicate-name",
        "duplicate-id",
        "duplicate-identity",
        "duplicate-handle",
    ] {
        let fixture = Fixture::new();
        drop(fixture.reserve("default"));
        drop(fixture.reserve("lab"));
        let lock = fixture.registry.directory.lock_file(LOCK).unwrap();
        let (mut locator, previous) = fixture.registry.load().unwrap();
        let before = fs::read(fixture.locator()).unwrap();
        match invalid {
            "version" => locator.version = 2,
            "temp-base" => locator.user_temp = fixture.root("different"),
            "id" => locator.entries[1].binding.id = "invalid".into(),
            "root" => locator.entries[1].binding.root = PathBuf::from("relative"),
            "temp-folder" => locator.entries[1].binding.temp_folder = fixture.root("different"),
            "duplicate-name" => {
                locator.entries[1].binding.name = locator.entries[0].binding.name.clone()
            }
            "duplicate-id" => locator.entries[1].binding.id = locator.entries[0].binding.id.clone(),
            "duplicate-identity" => {
                locator.entries[1].binding.identity = locator.entries[0].binding.identity
            }
            "duplicate-handle" => {
                locator.entries[1].binding.temp_handle =
                    locator.entries[0].binding.temp_handle.clone();
                locator.entries[1].binding.temp_folder =
                    locator.entries[0].binding.temp_folder.clone();
            }
            _ => unreachable!(),
        }
        assert!(
            fixture
                .registry
                .save(&locator, &lock, previous.as_ref())
                .is_err(),
            "writer accepted {invalid}"
        );
        assert_eq!(fs::read(fixture.locator()).unwrap(), before, "{invalid}");
        fixture.registry.load().unwrap();
    }
}

#[test]
fn a_stale_peer_identity_collision_cannot_poison_reservation_or_rebind() {
    for rebind in [false, true] {
        let (fixture, selected_name, selected_root) = if rebind {
            let (fixture, _) = restored_fixture();
            let root = fixture.root("lab");
            (fixture, "lab", root)
        } else {
            let fixture = Fixture::new();
            let root = fixture.root("fresh");
            fs::create_dir(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            (fixture, "fresh", root)
        };
        let default_id = fixture.reserve("default").id().to_owned();
        drop(fixture.reserve("peer"));
        let selected = Directory::open_root(&selected_root, false).unwrap();
        let lock = fixture.registry.directory.lock_file(LOCK).unwrap();
        let (mut locator, previous) = fixture.registry.load().unwrap();
        let peer = locator
            .entries
            .iter_mut()
            .find(|entry| entry.binding.name.as_str() == "peer")
            .unwrap();
        // Simulate ext4 reusing an unavailable peer's saved inode for the selected root.
        peer.binding.identity = selected.identity();
        fixture
            .registry
            .save(&locator, &lock, previous.as_ref())
            .unwrap();
        drop(lock);
        let before = fs::read(fixture.locator()).unwrap();
        let config_before = fs::read(selected_root.join(CONFIG)).ok();
        let error = if rebind {
            fixture
                .registry
                .rebind(Some(selected_name), |_| Ok(()))
                .unwrap_err()
        } else {
            match fixture
                .registry
                .reserve(Some(selected_name), &selected_root)
            {
                Err(error) => error,
                Ok(_) => panic!("identity collision must be refused before publication"),
            }
        };
        let text = error.to_string();
        assert!(
            text.contains("identity")
                && text.contains("peer")
                && text.contains(fixture.root("peer").to_str().unwrap()),
            "{text}"
        );
        assert_eq!(fs::read(fixture.locator()).unwrap(), before);
        assert_eq!(fs::read(selected_root.join(CONFIG)).ok(), config_before);
        fixture.registry.restore_temp_folders().unwrap();
        assert_eq!(fixture.reserve("default").id(), default_id);
    }
}

#[test]
fn rebind_rechecks_both_locator_binding_and_phase_after_confirmation() {
    for binding_change in [false, true] {
        let (fixture, _) = restored_fixture();
        let config = fixture.root("lab").join(CONFIG);
        let config_before = fs::read(&config).unwrap();
        let observed = std::cell::RefCell::new(Vec::new());
        let result = fixture.registry.rebind(Some("lab"), |_| {
            let lock = fixture.registry.directory.lock_file(LOCK).unwrap();
            let (mut locator, previous) = fixture.registry.load().unwrap();
            if binding_change {
                locator.entries[0].binding.id = org_host_auth::uuid_v7().unwrap();
            } else {
                locator.entries[0].phase = Phase::Reserved;
            }
            fixture
                .registry
                .save(&locator, &lock, previous.as_ref())
                .unwrap();
            *observed.borrow_mut() = fs::read(fixture.locator()).unwrap();
            Ok(())
        });
        assert!(
            matches!(result, Err(Error::RebindChanged { .. })),
            "binding_change={binding_change}: {result:?}"
        );
        assert_eq!(fs::read(fixture.locator()).unwrap(), *observed.borrow());
        assert_eq!(fs::read(&config).unwrap(), config_before);
    }
}

#[test]
fn rebind_rechecks_the_root_even_when_the_same_config_inode_moves_with_it() {
    let (fixture, _) = restored_fixture();
    let root = fixture.root("lab");
    let observed = fixture.root("observed-root");
    let config_before = fs::read(root.join(CONFIG)).unwrap();
    let locator_before = fs::read(fixture.locator()).unwrap();
    let result = fixture.registry.rebind(Some("lab"), |_| {
        fs::rename(&root, &observed).unwrap();
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        // Preserve the retained config-file capability; only the directory guard can catch this.
        fs::rename(observed.join(CONFIG), root.join(CONFIG)).unwrap();
        fs::write(root.join("sentinel"), b"replacement data").unwrap();
        Ok(())
    });
    assert!(
        matches!(result, Err(Error::RebindChanged { .. })),
        "{result:?}"
    );
    assert_eq!(fs::read(root.join(CONFIG)).unwrap(), config_before);
    assert_eq!(
        fs::read(root.join("sentinel")).unwrap(),
        b"replacement data"
    );
    assert_eq!(fs::read(fixture.locator()).unwrap(), locator_before);
}

#[test]
fn rebind_refuses_a_third_identity_on_preflight_and_after_a_crash_then_second_move() {
    for retry in [false, true] {
        let (fixture, _) = restored_fixture();
        let root = fixture.root("lab");
        if retry {
            let mut process = child(&fixture, "rebind-crash", &fixture.root("unused"));
            until(|| process.0.try_wait().unwrap().is_some());
            assert_eq!(process.0.wait().unwrap().code(), Some(78));
            let staged = fixture.root("staged-root");
            fs::rename(&root, &staged).unwrap();
            fs::create_dir(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            fs::rename(staged.join(CONFIG), root.join(CONFIG)).unwrap();
        } else {
            let third = Directory::open_root(&fixture.root("third"), true).unwrap();
            let mut config: Config = decode(&fs::read(root.join(CONFIG)).unwrap()).unwrap();
            config.binding.identity = third.identity();
            fs::write(root.join(CONFIG), encode(&config).unwrap()).unwrap();
        }
        let config_before = fs::read(root.join(CONFIG)).unwrap();
        let locator_before = fs::read(fixture.locator()).unwrap();
        let confirmed = std::cell::Cell::new(false);
        let result = fixture.registry.rebind(Some("lab"), |_| {
            confirmed.set(true);
            Ok(())
        });
        assert!(
            matches!(result, Err(Error::RebindRecoveryRequired { .. })),
            "retry={retry}: {result:?}"
        );
        assert!(!confirmed.get());
        assert_eq!(fs::read(root.join(CONFIG)).unwrap(), config_before);
        assert_eq!(fs::read(fixture.locator()).unwrap(), locator_before);
    }
}

/// The locator's lock is held only for a moment (a command locating its instance, a service
/// host reserving it at its start): a registry call that meets it held waits for it rather
/// than failing. Without that, a command run while a service starts (`agentic-org service
/// start`, then `service status`) made the start fail with the instance "busy". An instance's
/// root lock, which its host holds for as long as it runs, is still refused at once.
#[test]
fn a_registry_call_waits_for_the_locator_lock_a_moment_and_refuses_a_held_root_at_once() {
    const HELD: Duration = Duration::from_millis(300);
    let fixture = Fixture::new();
    let id = fixture.reserve("lab").id().to_owned();
    let root = fixture.root("lab");
    type Call<'a> = (&'a str, &'a dyn Fn() -> Result<(), Error>);
    let calls: [Call; 6] = [
        ("restore_temp_folders", &|| {
            fixture.registry.restore_temp_folders().map(drop)
        }),
        ("locate", &|| {
            let (located, _) = fixture.registry.locate(Some("lab"), &root)?;
            assert_eq!(located, id);
            Ok(())
        }),
        ("reserved", &|| {
            fixture.registry.reserved(Some("lab")).map(|r| assert!(r))
        }),
        ("saved_browser_ports", &|| {
            fixture.registry.saved_browser_ports().map(drop)
        }),
        ("reserve", &|| {
            assert_eq!(fixture.registry.reserve(Some("lab"), &root)?.id(), id);
            Ok(())
        }),
        // Its preview and confirmation take no lock; its revalidation waits for it.
        ("rebind", &|| {
            fixture.registry.rebind(Some("lab"), |_| Ok(()))
        }),
    ];
    for (name, call) in calls {
        let held = fixture.registry.directory.lock_file(LOCK).unwrap();
        let taken = Instant::now();
        let releaser = thread::spawn(move || {
            thread::sleep(HELD);
            drop(held);
        });
        let result = call();
        let waited = taken.elapsed();
        releaser.join().unwrap();
        assert!(result.is_ok(), "{name}: {result:?}");
        assert!(
            waited >= HELD,
            "{name} did not wait for the lock: {waited:?}"
        );
    }

    let running = fixture.reserve("lab");
    let asked = Instant::now();
    assert!(matches!(
        fixture.registry.reserve(Some("lab"), &root),
        Err(Error::Busy(_))
    ));
    assert!(asked.elapsed() < LOCK_WAIT / 2, "{:?}", asked.elapsed());
    drop(running);
}

#[test]
fn rebind_confirms_without_locks_then_preserves_the_instance_and_office_handles() {
    let (fixture, id) = restored_fixture();
    let before = fs::read(fixture.root("lab").join(CONFIG)).unwrap();
    fixture
        .registry
        .rebind(Some("lab"), |preview| {
            assert!(preview.description().contains(&id));
            assert!(preview.description().contains("lab"));
            let registry_lock = fixture.registry.directory.lock_file(LOCK).unwrap();
            let mut root = Directory::open(&fixture.root("lab"), false).unwrap();
            root.lock_root().unwrap();
            drop(root);
            drop(registry_lock);
            Ok(())
        })
        .unwrap();
    let mut instance = fixture.reserve("lab");
    assert_eq!(instance.id(), id);
    assert_eq!(
        instance.allocate_office_temp("01OFFICE").unwrap(),
        instance.temp_folder().join(
            decode::<Config>(&before)
                .unwrap()
                .office_temp_handles
                .get("01OFFICE")
                .unwrap()
        )
    );
    assert_eq!(
        fs::read(instance.root().join("sentinel")).unwrap(),
        b"restored data"
    );
}

#[test]
fn declined_or_changed_confirmation_leaves_the_current_files_untouched() {
    let (fixture, _) = restored_fixture();
    let config_path = fixture.root("lab").join(CONFIG);
    let locator_before = fs::read(fixture.locator()).unwrap();
    let config_before = fs::read(&config_path).unwrap();
    assert!(matches!(
        fixture
            .registry
            .rebind(Some("lab"), |_| Err(Error::RebindUnconfirmed)),
        Err(Error::RebindUnconfirmed)
    ));
    assert_eq!(fs::read(&config_path).unwrap(), config_before);
    assert_eq!(fs::read(fixture.locator()).unwrap(), locator_before);
    let mut config: Config = decode(&config_before).unwrap();
    config
        .office_temp_handles
        .insert("01OTHER".into(), "zzz".into());
    let changed = encode(&config).unwrap();
    assert!(matches!(
        fixture.registry.rebind(Some("lab"), |_| {
            fs::write(&config_path, &changed).unwrap();
            Ok(())
        }),
        Err(Error::RebindChanged { .. })
    ));
    assert_eq!(fs::read(&config_path).unwrap(), changed);
    assert_eq!(fs::read(fixture.locator()).unwrap(), locator_before);
}

#[test]
fn a_crash_between_rebind_writes_requires_explicit_retry_without_reminting() {
    let (fixture, id) = restored_fixture();
    let locator_before = fs::read(fixture.locator()).unwrap();
    let config_path = fixture.root("lab").join(CONFIG);
    let mut process = child(&fixture, "rebind-crash", &fixture.root("unused"));
    until(|| process.0.try_wait().unwrap().is_some());
    assert_eq!(process.0.wait().unwrap().code(), Some(78));
    let staged = fs::read(&config_path).unwrap();
    assert_eq!(fs::read(fixture.locator()).unwrap(), locator_before);
    assert!(fixture
        .registry
        .reserve(Some("lab"), &fixture.root("lab"))
        .is_err());
    assert_eq!(fs::read(&config_path).unwrap(), staged);
    fixture.registry.rebind(Some("lab"), |_| Ok(())).unwrap();
    assert_eq!(fs::read(&config_path).unwrap(), staged);
    assert_eq!(fixture.reserve("lab").id(), id);
}

#[test]
fn concurrent_start_and_rebind_finish_with_a_bounded_process_join() {
    let fixture = Fixture::new();
    drop(fixture.reserve("lab"));
    let mut process = child(&fixture, "rebind-concurrent", &fixture.root("unused"));
    until(|| process.0.try_wait().unwrap().is_some());
    assert!(process.0.wait().unwrap().success());
    fixture.reserve("lab").verify().unwrap();
}

fn restored_fixture() -> (Fixture, String) {
    let fixture = Fixture::new();
    let mut instance = fixture.reserve("lab");
    let id = instance.id().to_owned();
    instance.allocate_office_temp("01OFFICE").unwrap();
    drop(instance);
    let root = fixture.root("lab");
    let old = fixture.root("old-lab");
    fs::rename(&root, &old).unwrap();
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::copy(old.join(CONFIG), root.join(CONFIG)).unwrap();
    fs::write(root.join("sentinel"), b"restored data").unwrap();
    (fixture, id)
}

#[test]
fn managed_layout_keeps_employee_homes_outside_office_control_state() {
    let fixture = Fixture::new();
    let instance = fixture.reserve("lab");
    let paths = instance.prepare_layout().unwrap();
    assert_eq!(paths.office_home, instance.root().join("office-state"));
    assert_eq!(paths.agents, instance.root().join("agents"));
    assert!(!paths.agents.starts_with(&paths.office_home));
    for path in [
        &paths.office_home,
        &paths.agents,
        &paths.office_home.join("offices"),
        &paths.office_home.join("logs"),
    ] {
        let metadata = fs::symlink_metadata(path).unwrap();
        assert!(metadata.is_dir());
        assert_eq!(metadata.mode() & 0o7777, 0o700);
    }
    fs::write(paths.agents.join("sentinel"), b"employee data").unwrap();
    instance.prepare_layout().unwrap();
    assert_eq!(
        fs::read(paths.agents.join("sentinel")).unwrap(),
        b"employee data"
    );
}

#[test]
fn managed_layout_refuses_unsafe_existing_children_without_repairing_them() {
    for child in ["office-state", "agents"] {
        let fixture = Fixture::new();
        let instance = fixture.reserve("lab");
        let target = fixture.root("outside");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("sentinel"), b"outside").unwrap();
        let path = instance.root().join(child);
        symlink(&target, &path).unwrap();
        assert!(instance.prepare_layout().is_err());
        assert!(fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(target.join("sentinel")).unwrap(), b"outside");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(instance.prepare_layout().is_err());
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o755);
    }
}

#[test]
fn names_have_one_portable_spelling_and_default_is_explicit() {
    assert_eq!(Name::parse(None).unwrap().as_str(), "default");
    for name in ["default", "lab", "a-1", "0", &"a".repeat(32)] {
        assert_eq!(Name::parse(Some(name)).unwrap().as_str(), name);
    }
    for name in [
        "",
        ".",
        "..",
        "../lab",
        "a/b",
        "Lab",
        " lab",
        "é",
        "-lab",
        &"a".repeat(33),
    ] {
        assert!(Name::parse(Some(name)).is_err(), "{name}");
    }
}

#[test]
fn reservation_is_private_durable_and_reopens_without_changing_identity() {
    let fixture = Fixture::new();
    let instance = fixture
        .registry
        .reserve(None, &fixture.root("default"))
        .unwrap();
    assert_eq!(instance.name(), "default");
    assert!(org_proto::is_uuid_v7(instance.id()));
    assert_eq!(instance.root(), fixture.root("default"));
    let id = instance.id().to_owned();
    let config = fs::read(instance.root().join(CONFIG)).unwrap();
    let locator = fs::read(fixture.locator()).unwrap();
    for file in [fixture.locator(), instance.root().join(CONFIG)] {
        assert_eq!(fs::metadata(file).unwrap().mode() & 0o7777, 0o600);
    }
    assert_eq!(
        fs::metadata(instance.root()).unwrap().mode() & 0o7777,
        0o700
    );
    drop(instance);
    let reopened = fixture
        .registry
        .reserve(None, &fixture.root("default"))
        .unwrap();
    assert_eq!(reopened.id(), id);
    assert_eq!(fs::read(reopened.root().join(CONFIG)).unwrap(), config);
    assert_eq!(fs::read(fixture.locator()).unwrap(), locator);
}

#[test]
fn separate_instances_can_hold_independent_roots_concurrently() {
    let fixture = Fixture::new();
    let first = fixture.reserve("default");
    let second = fixture.reserve("lab");
    assert_ne!(first.id(), second.id());
    assert_ne!(first.root(), second.root());
    first.verify().unwrap();
    second.verify().unwrap();
}

#[test]
fn same_root_cannot_be_reserved_under_another_name() {
    let fixture = Fixture::new();
    let first = fixture.reserve("default");
    let original = fs::read(first.root().join(CONFIG)).unwrap();
    let locator = fs::read(fixture.locator()).unwrap();
    assert!(matches!(
        fixture.registry.reserve(Some("lab"), first.root()),
        Err(Error::ReservedRoot { .. })
    ));
    assert_eq!(fs::read(first.root().join(CONFIG)).unwrap(), original);
    assert_eq!(fs::read(fixture.locator()).unwrap(), locator);
}

#[test]
fn an_unavailable_peers_reused_inode_cannot_reserve_an_unrelated_ancestor() {
    let fixture = Fixture::new();
    drop(fixture.reserve("lab"));
    let lab = fixture.root("lab");
    fs::remove_file(lab.join(CONFIG)).unwrap();
    fs::remove_dir(&lab).unwrap();
    let parent = fixture.root("new-parent");
    fs::create_dir(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    let reused = Directory::open(&parent, false).unwrap().identity();
    let lock = fixture.registry.directory.lock_file(LOCK).unwrap();
    let (mut locator, previous) = fixture.registry.load().unwrap();
    locator.entries[0].binding.identity = reused;
    fixture
        .registry
        .save(&locator, &lock, previous.as_ref())
        .unwrap();
    drop(lock);
    let instance = fixture
        .registry
        .reserve(Some("fresh"), &parent.join("fresh"))
        .unwrap();
    instance.verify().unwrap();
}

#[test]
fn an_unavailable_other_instance_does_not_block_default_or_release_its_reservations() {
    for replaced in [false, true] {
        let fixture = Fixture::new();
        let default = fixture.reserve("default");
        let id = default.id().to_owned();
        drop(default);
        let lab = fixture.reserve("lab");
        drop(lab);
        let lab_path = fixture.root("lab");
        let moved = fixture.root("moved-lab");
        fs::rename(&lab_path, &moved).unwrap();
        if replaced {
            fs::create_dir(&lab_path).unwrap();
            fs::set_permissions(&lab_path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let reopened = fixture
            .registry
            .reserve(None, &fixture.root("default"))
            .unwrap_or_else(|error| panic!("unrelated lab must not block default: {error}"));
        assert_eq!(reopened.id(), id);
        assert!(fixture
            .registry
            .reserve(Some("takeover"), &lab_path)
            .is_err());
        assert!(fixture.registry.reserve(Some("takeover"), &moved).is_err());
        let error = match fixture.registry.reserve(Some("lab"), &lab_path) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("changed lab root must not be adopted"),
        };
        assert!(
            error.contains("lab") && error.contains(lab_path.to_str().unwrap()),
            "{error}"
        );
        assert!(!error.contains("repair its reservation; repair"), "{error}");
        assert!(error.contains("agentic-org instance rebind lab"), "{error}");
    }
}

/// An unavailable root keeps every spelling this system's filesystems may take for its name.
/// Where the composed and the decomposed spelling may be one name (macOS), the second cannot
/// be claimed while the first is unavailable and neither path appears; where names are bytes
/// (GNU/Linux), it is another name and is claimed.
#[test]
fn an_unavailable_root_reserves_unicode_normalization_aliases() {
    let fixture = Fixture::new();
    let composed = fixture.root("caf\u{e9}");
    let decomposed = fixture.root("cafe\u{301}");
    // The platform's fixed fact about this system's file names, not the comparison the
    // registry itself calls: exactly one outcome is accepted on each kind of system.
    let one_name = org_platform_host::testing::names::equivalent_spellings_are_one_name().unwrap();
    let held = fixture.registry.reserve(Some("lab"), &composed).unwrap();
    drop(held);
    fs::rename(&composed, fixture.root("moved-lab")).unwrap();
    let claimed = fixture.registry.reserve(Some("other"), &decomposed);
    if one_name {
        assert!(
            claimed.is_err(),
            "an unavailable NFC path must not be taken over through its NFD spelling"
        );
        assert!(!composed.exists() && !decomposed.exists());
    } else {
        // Names are bytes: the other spelling is another name, and a free root.
        if let Err(error) = claimed {
            panic!("another name was refused as an alias: {error}");
        }
        assert!(!composed.exists());
    }
}

/// The spellings a system may take for the same names are the platform's rule
/// (`org_platform_host::names::paths_may_alias`, tested there); a new claim against an unavailable
/// root applies it, a claim against an available one compares plain prefixes only.
#[test]
fn unavailable_path_comparison_adds_the_platforms_aliases_to_plain_prefixes() {
    for (a, b) in [
        ("/data/CAF\u{c9}", "/data/cafe\u{301}/child"),
        ("/data/caf\u{e9}", "/data/cafe"),
        ("/data/caf\u{e9}", "/data/caf\u{e9}2"),
    ] {
        let (a, b) = (Path::new(a), Path::new(b));
        assert_eq!(
            paths_overlap(a, b, true),
            org_platform_host::names::paths_may_alias(a, b).unwrap()
        );
        assert!(!paths_overlap(a, b, false));
    }
    for unavailable in [false, true] {
        assert!(paths_overlap(
            Path::new("/data/lab"),
            Path::new("/data/lab/child"),
            unavailable
        ));
        assert!(paths_overlap(
            Path::new("/data/lab/child"),
            Path::new("/data/lab"),
            unavailable
        ));
    }
}

#[test]
fn every_control_symlink_is_refused_without_changing_its_valid_target() {
    for control in ["instance.json", "instances.json", "registry.lock"] {
        let fixture = Fixture::new();
        let instance = fixture.reserve("lab");
        drop(instance);
        fixture.reserve("lab").verify().unwrap();
        let path = if control == CONFIG {
            fixture.root("lab").join(control)
        } else {
            fixture.root("locator").join(control)
        };
        let target = fixture.root("target");
        let before = fs::read(&path).unwrap();
        fs::rename(&path, &target).unwrap();
        let inode = fs::metadata(&target).unwrap().ino();
        symlink(&target, &path).unwrap();
        assert!(
            fixture
                .registry
                .reserve(Some("lab"), &fixture.root("lab"))
                .is_err(),
            "{control}"
        );
        assert_eq!(fs::read(&target).unwrap(), before, "{control}");
        assert_eq!(fs::metadata(&target).unwrap().ino(), inode);
    }
}

#[test]
fn an_empty_locator_still_refuses_a_changed_user_temp_base_with_its_own_diagnostic() {
    let fixture = Fixture::new();
    let locator = Locator {
        version: 1,
        user_temp: fixture.root("different"),
        entries: Vec::new(),
    };
    let lock = fixture.registry.directory.lock_file(LOCK).unwrap();
    // Inject corrupt persisted bytes below the validated writer to exercise read-side diagnostics.
    fixture
        .registry
        .directory
        .publish(REGISTRY, &encode(&locator).unwrap(), None)
        .unwrap();
    drop(lock);
    let message = match fixture.registry.restore_temp_folders() {
        Err(error) => error.to_string(),
        Ok(_) => panic!("changed user temp base accepted"),
    };
    assert!(message.contains("user temp base"), "{message}");
    assert!(!message.contains("version or entry count"), "{message}");
}

#[test]
fn same_name_cannot_move_to_a_new_root() {
    let fixture = Fixture::new();
    let first = fixture.reserve("lab");
    let other = fixture.root("elsewhere");
    match fixture.registry.reserve(Some("lab"), &other) {
        Err(error) => assert!(matches!(error, Error::Conflict(_)), "{error:?}"),
        Ok(_) => panic!("name unexpectedly rebound"),
    }
    assert!(!other.exists());
    first.verify().unwrap();
}

#[test]
fn nested_roots_are_refused_before_creating_or_mutating_them() {
    let fixture = Fixture::new();
    let first = fixture.reserve("parent");
    let child = first.root().join("child");
    assert!(fixture.registry.reserve(Some("child"), &child).is_err());
    assert!(!child.exists());
    let parent = fixture.base();
    let before: Vec<_> = fs::read_dir(&parent)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(fixture.registry.reserve(Some("outer"), &parent).is_err());
    let after: Vec<_> = fs::read_dir(parent)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(before, after);
}

#[test]
fn unknown_nonempty_or_copied_roots_are_never_adopted() {
    let fixture = Fixture::new();
    let root = fixture.root("unknown");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(root.join("sentinel"), b"existing data").unwrap();
    assert!(matches!(
        fixture.registry.reserve(Some("unknown"), &root),
        Err(Error::Conflict(_))
    ));
    assert_eq!(fs::read(root.join("sentinel")).unwrap(), b"existing data");
    assert!(!root.join(CONFIG).exists());
    let original = fixture.reserve("original");
    let copy = fixture.root("copy");
    fs::create_dir(&copy).unwrap();
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o700)).unwrap();
    fs::copy(original.root().join(CONFIG), copy.join(CONFIG)).unwrap();
    assert!(matches!(
        fixture.registry.reserve(Some("copy"), &copy),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn a_ready_instance_never_regenerates_missing_or_corrupt_configuration() {
    let fixture = Fixture::new();
    let instance = fixture.reserve("lab");
    let config = instance.root().join(CONFIG);
    let locator = fs::read(fixture.locator()).unwrap();
    drop(instance);
    fs::remove_file(&config).unwrap();
    assert!(matches!(
        fixture.registry.reserve(Some("lab"), &fixture.root("lab")),
        Err(Error::Unsafe(_))
    ));
    assert!(!config.exists());
    for bytes in [b"not JSON".to_vec(), vec![b'x'; MAX_BYTES + 1]] {
        fs::write(&config, &bytes).unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(fixture
            .registry
            .reserve(Some("lab"), &fixture.root("lab"))
            .is_err());
        assert_eq!(fs::read(&config).unwrap(), bytes);
    }
    assert_eq!(fs::read(fixture.locator()).unwrap(), locator);
}

#[test]
fn an_interrupted_reservation_reuses_its_committed_id() {
    let fixture = Fixture::new();
    let instance = fixture.reserve("lab");
    let id = instance.id().to_owned();
    let config_path = instance.root().join(CONFIG);
    drop(instance);
    // Crash fixtures at the two publication boundaries: reserved before config, and
    // config durably present before the ready marker. Neither may mint another ID.
    for remove_config in [true, false] {
        let lock = fixture.registry.directory.lock_file(LOCK).unwrap();
        let (mut locator, previous) = fixture.registry.load().unwrap();
        locator.entries[0].phase = Phase::Reserved;
        fixture
            .registry
            .save(&locator, &lock, previous.as_ref())
            .unwrap();
        drop(lock);
        if remove_config {
            fs::remove_file(&config_path).unwrap();
        }
        let resumed = fixture.reserve("lab");
        assert_eq!(resumed.id(), id);
        resumed.verify().unwrap();
        drop(resumed);
    }
}

#[test]
fn replaced_or_relocated_root_is_refused_without_writing_to_replacement() {
    let fixture = Fixture::new();
    let instance = fixture.reserve("lab");
    let path = fixture.root("lab");
    let moved = fixture.root("moved");
    fs::rename(&path, &moved).unwrap();
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(instance.verify().is_err());
    assert!(fixture.registry.reserve(Some("lab"), &path).is_err());
    assert!(!path.join(CONFIG).exists());
    let mut actual = Directory::open(&moved, false).unwrap();
    assert!(matches!(actual.lock_root(), Err(Error::Busy(_))));
}

#[test]
fn symlinks_in_final_and_intermediate_components_are_refused() {
    let fixture = Fixture::new();
    let instance = fixture.reserve("lab");
    let alias = fixture.root("alias");
    symlink(instance.root(), &alias).unwrap();
    assert!(fixture.registry.reserve(Some("alias"), &alias).is_err());
    assert!(fixture
        .registry
        .reserve(Some("nested"), &alias.join("nested"))
        .is_err());
    assert!(!instance.root().join("nested").exists());
    assert!(Registry::open(&alias.join("locator"), &fixture.root("temp")).is_err());
    assert!(!instance.root().join("locator").exists());
}

#[test]
fn hardlinked_world_readable_and_special_control_files_are_refused() {
    let fixture = Fixture::new();
    let instance = fixture.reserve("lab");
    let config = instance.root().join(CONFIG);
    let original = fs::read(&config).unwrap();
    drop(instance);
    let alias = fixture.root("linked-config");
    fs::hard_link(&config, &alias).unwrap();
    assert!(fixture
        .registry
        .reserve(Some("lab"), &fixture.root("lab"))
        .is_err());
    assert_eq!(fs::read(&alias).unwrap(), original);
    fs::remove_file(&alias).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(fixture
        .registry
        .reserve(Some("lab"), &fixture.root("lab"))
        .is_err());
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
    fs::remove_file(&config).unwrap();
    let fifo = std::ffi::CString::new(config.as_os_str().as_encoded_bytes()).unwrap();
    // Creates only a test-owned temporary FIFO.
    org_platform::posix::make_fifo(&fifo, 0o600).unwrap();
    assert!(fixture
        .registry
        .reserve(Some("lab"), &fixture.root("lab"))
        .is_err());
}

#[test]
fn unknown_versions_fields_duplicate_bindings_and_oversize_locators_fail_closed() {
    let fixture = Fixture::new();
    let instance = fixture.reserve("lab");
    let config = fs::read(instance.root().join(CONFIG)).unwrap();
    drop(instance);
    let original = fs::read(fixture.locator()).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let mut version = value.clone();
    version["version"] = 2.into();
    let mut unknown = value.clone();
    unknown["unexpected"] = true.into();
    let mut duplicate = value.clone();
    duplicate["entries"]
        .as_array_mut()
        .unwrap()
        .push(value["entries"][0].clone());
    let mut invalid_id = value.clone();
    invalid_id["entries"][0]["binding"]["id"] = "not-an-id".into();
    for bytes in [
        serde_json::to_vec(&version).unwrap(),
        serde_json::to_vec(&unknown).unwrap(),
        serde_json::to_vec(&duplicate).unwrap(),
        serde_json::to_vec(&invalid_id).unwrap(),
        vec![b'x'; MAX_BYTES + 1],
    ] {
        fs::write(fixture.locator(), &bytes).unwrap();
        assert!(fixture
            .registry
            .reserve(Some("lab"), &fixture.root("lab"))
            .is_err());
        assert_eq!(fs::read(fixture.locator()).unwrap(), bytes);
        assert_eq!(fs::read(fixture.root("lab").join(CONFIG)).unwrap(), config);
    }
}

#[test]
fn same_office_id_in_two_instances_gets_distinct_persistent_temp_folders() {
    let fixture = Fixture::new();
    let mut first = fixture.reserve("default");
    let mut second = fixture.reserve("lab");
    let a = first.allocate_office_temp("01OFFICE").unwrap();
    let b = second.allocate_office_temp("01OFFICE").unwrap();
    assert_ne!(a, b);
    assert_eq!(a.parent(), Some(first.temp_folder()));
    assert_eq!(b.parent(), Some(second.temp_folder()));
    assert!(temp::valid(a.file_name().unwrap().to_str().unwrap()));
    assert!(temp::valid(b.file_name().unwrap().to_str().unwrap()));
    assert_eq!(fs::metadata(&a).unwrap().mode() & 0o7777, 0o700);
    assert_eq!(first.allocate_office_temp("01OFFICE").unwrap(), a);
    fs::remove_dir(&a).unwrap();
    drop(first);
    let mut reopened = fixture.reserve("default");
    assert_eq!(reopened.allocate_office_temp("01OFFICE").unwrap(), a);
    assert!(
        a.is_dir(),
        "recorded handle is restored instead of replaced"
    );
    let other = reopened.allocate_office_temp("02OFFICE").unwrap();
    assert_ne!(other, a);
    assert!(b.is_dir());
}

#[test]
fn startup_restores_all_registered_instance_temp_folders_without_reallocating() {
    let fixture = Fixture::new();
    let first = fixture.reserve("default");
    let second = fixture.reserve("lab");
    let a = first.temp_folder().to_owned();
    let b = second.temp_folder().to_owned();
    assert_ne!(a, b);
    let original = fs::read(fixture.locator()).unwrap();
    fs::remove_dir(&a).unwrap();
    fs::remove_dir(&b).unwrap();
    fs::remove_dir(a.parent().unwrap()).unwrap();
    let mut restored = fixture.registry.restore_temp_folders().unwrap();
    let mut expected = vec![a.clone(), b.clone()];
    restored.sort();
    expected.sort();
    assert_eq!(restored, expected);
    assert!(a.is_dir() && b.is_dir());
    assert_eq!(fs::read(fixture.locator()).unwrap(), original);
}

#[test]
fn user_temp_base_cannot_change_or_overlap_control_roots() {
    let fixture = Fixture::new();
    let instance = fixture.reserve("lab");
    let other = fixture.root("other-temp");
    fs::create_dir(&other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    let changed = Registry::open(&fixture.root("locator"), &other).unwrap();
    assert!(changed.restore_temp_folders().is_err());
    assert!(fixture
        .registry
        .reserve(Some("nested"), &fixture.root("temp").join("nested"))
        .is_err());
    assert!(!fixture.root("temp").join("nested").exists());
    assert!(Registry::open(&fixture.root("temp").join("locator"), &fixture.root("temp")).is_err());
    instance.verify().unwrap();
}

#[test]
fn invalid_office_handles_and_symlink_temp_targets_fail_closed() {
    let fixture = Fixture::new();
    let mut instance = fixture.reserve("lab");
    let office = instance.allocate_office_temp("01OFFICE").unwrap();
    let config = instance.root().join(CONFIG);
    let original = fs::read(&config).unwrap();
    let mut bad: serde_json::Value = serde_json::from_slice(&original).unwrap();
    bad["office_temp_handles"]["02OFFICE"] = bad["office_temp_handles"]["01OFFICE"].clone();
    fs::write(&config, serde_json::to_vec(&bad).unwrap()).unwrap();
    assert!(instance.allocate_office_temp("03OFFICE").is_err());
    fs::write(&config, &original).unwrap();
    let text = String::from_utf8(original.clone()).unwrap();
    let handle = office.file_name().unwrap().to_str().unwrap();
    let one = format!("\"01OFFICE\":\"{handle}\"");
    let duplicated = text.replace(&one, &format!("{one},{one}"));
    assert_ne!(duplicated, text);
    fs::write(&config, duplicated).unwrap();
    assert!(
        instance.verify().is_err(),
        "duplicate JSON map keys must not overwrite a record"
    );
    fs::write(&config, original).unwrap();
    fs::remove_dir(&office).unwrap();
    let elsewhere = fixture.root("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, &office).unwrap();
    assert!(instance.allocate_office_temp("01OFFICE").is_err());
    assert!(fs::read_dir(&elsewhere).unwrap().next().is_none());
}

#[test]
fn temp_base_validation_precedes_locator_mutation() {
    let fixture = Fixture::new();
    let base = fixture.root("a-very-long-user-temp-base-that-exceeds-the-session-path-budget");
    fs::create_dir(&base).unwrap();
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
    let locator = fixture.root("other-locator");
    assert!(Registry::open(&locator, &base).is_err());
    assert!(!locator.exists());
}

#[test]
fn every_owned_temp_level_is_revalidated_before_allocating() {
    let fixture = Fixture::new();
    let mut instance = fixture.reserve("lab");
    let ancestor = fixture.root("temp").join("ao");
    fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(instance.allocate_office_temp("01OFFICE").is_err());
    assert!(instance.verify().is_err());
    assert!(fixture.registry.restore_temp_folders().is_err());
    fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o700)).unwrap();
    instance.allocate_office_temp("01OFFICE").unwrap();
}

// Child-only environment is set on Command; tests never mutate the parent's environment.
const CHILD: &str = "ORG_INSTANCE_TEST_CHILD";
const CHILD_TEST: &str = "registry::tests::reservation_child";
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn child(fixture: &Fixture, mode: &str, output: &Path) -> Process {
    // Match the host's macOS two-step pipe/socket close-on-exec discipline.
    let _spawn = SPAWN_LOCK.lock().unwrap();
    Process(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CHILD_TEST, "--nocapture"])
            .env(CHILD, mode)
            .env("ORG_INSTANCE_TEST_BASE", fixture.base())
            .env("ORG_INSTANCE_TEST_OUTPUT", output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    )
}

fn until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !condition() {
        assert!(Instant::now() < deadline, "child fixture timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn reservation_child() {
    let Some(mode) = std::env::var_os(CHILD) else {
        return;
    };
    let base = PathBuf::from(std::env::var_os("ORG_INSTANCE_TEST_BASE").unwrap());
    let output = PathBuf::from(std::env::var_os("ORG_INSTANCE_TEST_OUTPUT").unwrap());
    let registry = Registry::open(&base.join("locator"), &base.join("temp")).unwrap();
    if mode == "rebind-crash" {
        registry
            .rebind_after_config(Some("lab"), |_| Ok(()), || std::process::exit(78))
            .unwrap();
        panic!("crash hook was not called");
    }
    if mode == "rebind-concurrent" {
        thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..32 {
                    match registry.reserve(Some("lab"), &base.join("lab")) {
                        Ok(instance) => drop(instance),
                        Err(Error::Busy(_)) => {}
                        Err(error) => panic!("{error}"),
                    }
                }
            });
            scope.spawn(|| {
                for _ in 0..32 {
                    match registry.rebind(Some("lab"), |_| Ok(())) {
                        Ok(()) | Err(Error::Busy(_)) => {}
                        Err(error) => panic!("{error}"),
                    }
                }
            });
        });
        registry.rebind(Some("lab"), |_| Ok(())).unwrap();
        registry.reserve(Some("lab"), &base.join("lab")).unwrap();
        return;
    }
    if mode == "busy" {
        assert!(matches!(
            registry.reserve(Some("lab"), &base.join("lab")),
            Err(Error::Busy(_))
        ));
        return;
    }
    let mut opened = None;
    until(|| match registry.reserve(Some("lab"), &base.join("lab")) {
        Ok(instance) => {
            opened = Some(instance);
            true
        }
        Err(Error::Busy(_)) => false,
        Err(error) => panic!("{error}"),
    });
    let instance = opened.unwrap();
    fs::write(output, instance.id()).unwrap();
    if mode == "hold" {
        loop {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[test]
fn root_lock_excludes_an_independent_process_and_releases_on_drop() {
    let fixture = Fixture::new();
    let held = fixture.reserve("lab");
    let mut contender = child(&fixture, "busy", &fixture.root("unused"));
    until(|| contender.0.try_wait().unwrap().is_some());
    assert!(contender.0.wait().unwrap().success());
    let id = held.id().to_owned();
    drop(held);
    assert_eq!(fixture.reserve("lab").id(), id);
}

#[test]
fn concurrent_process_reservations_reuse_one_identity() {
    let fixture = Fixture::new();
    let first_output = fixture.root("first-result");
    let second_output = fixture.root("second-result");
    let mut first = child(&fixture, "reserve", &first_output);
    let mut second = child(&fixture, "reserve", &second_output);
    until(|| first.0.try_wait().unwrap().is_some() && second.0.try_wait().unwrap().is_some());
    assert!(first.0.wait().unwrap().success());
    assert!(second.0.wait().unwrap().success());
    assert_eq!(
        fs::read_to_string(first_output).unwrap(),
        fs::read_to_string(second_output).unwrap()
    );
    fixture.reserve("lab").verify().unwrap();
}

#[test]
fn a_crashed_owner_releases_its_lock_without_losing_identity() {
    let fixture = Fixture::new();
    let output = fixture.root("result");
    let mut owner = child(&fixture, "hold", &output);
    until(|| fs::metadata(&output).is_ok_and(|metadata| metadata.len() == 36));
    let id = fs::read_to_string(&output).unwrap();
    assert!(matches!(
        fixture.registry.reserve(Some("lab"), &fixture.root("lab")),
        Err(Error::Busy(_))
    ));
    owner.0.kill().unwrap();
    owner.0.wait().unwrap();
    assert_eq!(fixture.reserve("lab").id(), id);
}

/// The host's one instance-ID format check accepts only canonical lowercase UUIDv7 text: a
/// ULID (the earlier form), uppercase UUIDv7 and another UUID version are refused.
#[test]
fn instance_ids_are_canonical_lowercase_uuid_v7() {
    let minted = org_host_auth::uuid_v7().unwrap();
    assert!(super::valid_instance_id(&minted));
    assert!(super::valid_instance_id(
        "0190a5d2-7c3e-7a01-8b2c-3d4e5f607182"
    ));
    for refused in [
        "01ARZ3NDEKTSV4RRFFQ69G5FAV",
        "0190A5D2-7C3E-7A01-8B2C-3D4E5F607182",
        "0190a5d2-7c3e-4a01-8b2c-3d4e5f607182",
        "",
    ] {
        assert!(!super::valid_instance_id(refused), "{refused}");
    }
}
