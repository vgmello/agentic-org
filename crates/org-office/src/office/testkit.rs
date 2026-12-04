//! An HQ office for tests (ENG-2): created through the production creation path, in a
//! temporary folder, on the memory engine unless another is chosen, with a fake writer
//! custody that applies the host's rule for every confirmation (F4) and a fixed clock.
//! Its organization is `organization::testkit::creation_command`'s.

use std::{path::Path, sync::Arc};

use org_proto::selected_bootstrap::{CreatorV1, PlanV1, PreparedV1};
use org_store::{
    testkit::{identity, FakeCustody, FixedClock},
    Clock, WriterAuthority,
};

use super::{Custody, DataRoots, Office, Options};
use crate::{
    error::OfficeError,
    hq_creation::{Binding, LocalRecord},
    key::Key,
    model::{NewOffice, OfficeRole},
    office_local::testkit::ca_material,
    organization::{testkit::creation_command, testkit::CREATION_AT},
    store::open::EngineChoice,
};

/// The creation request's canonical UUIDv7 operation ID.
pub const OPERATION: &str = "01563e3a-b5d3-7d67-9931-87bee64c0af5";
/// The CA material's seed.
pub const CA_SEED: u8 = 1;

/// What [`Office::for_test`] makes.
#[derive(Clone, Debug)]
pub struct TestOffice {
    pub engine: EngineChoice,
}

impl TestOffice {
    /// Builds a [`TestOffice`] configured with an explicitly injected SQLite storage backend.
    pub fn sqlite(backend: Arc<dyn crate::store::backend::OfficeStorageBackend>) -> Self {
        Self {
            engine: EngineChoice::Sqlite(backend),
        }
    }
}

impl Default for TestOffice {
    fn default() -> Self {
        Self {
            engine: EngineChoice::Memory,
        }
    }
}

/// The request of the suite's creation: the office and organization of
/// `org_store::testkit::identity`, with `creation_command`'s records.
pub fn request() -> (NewOffice, Binding) {
    let command = creation_command();
    let prepared = PreparedV1 {
        plan: PlanV1 {
            version: 1,
            name: command.name.clone(),
            slug: command.slug.clone(),
            repository_remote_url: command.repository_remote_url.clone(),
            state_branch: command.state_branch.clone(),
        },
        organization_id: command.organization_id.to_string(),
        office_id: command.office_id.to_string(),
        repository_id: command.repository_id.to_string(),
        home_team_id: command.team_id.to_string(),
        hr_employee_id: command.hr_employee_id.to_string(),
        creator: CreatorV1 {
            employee_id: command.creator.employee_id.to_string(),
            name: command.creator.name.clone(),
            handle: command.creator.handle.clone(),
        },
    };
    let new = NewOffice {
        office_id: prepared.office_id.clone(),
        office_name: command.office_name.clone(),
        role: OfficeRole::Hq,
        org_id: prepared.organization_id.clone(),
        org_name: prepared.plan.name.clone(),
    };
    let binding = Binding {
        operation_id: OPERATION.into(),
        owner_member_id: prepared.creator.employee_id.clone(),
        bootstrap: prepared,
    };
    (new, binding)
}

/// The CA record the suite's creation commits, made from `seed`.
pub fn record(seed: u8) -> Result<LocalRecord, OfficeError> {
    let here = identity();
    let material = ca_material(&here.organization_id, seed);
    LocalRecord::new(
        here.organization_id.to_string(),
        OPERATION.into(),
        material.public_key,
        material.package,
        material.wrapped_ca_key,
    )
}

/// The office folder and data roots under `root`. The roots are made, as the host makes
/// them when it reserves the office's custody.
pub fn places(root: &Path) -> (std::path::PathBuf, DataRoots) {
    let here = identity();
    let folder = root.join("home/offices").join(here.office_id.as_str());
    let data = root.join("data").join(here.organization_id.as_str());
    let roots = DataRoots {
        durable: data.join("durable"),
        runtime: data.join("runtime"),
    };
    for made in [&roots.durable, &roots.runtime] {
        std::fs::create_dir_all(made).expect("a data root");
    }
    (folder, roots)
}

pub fn custody(authority: Arc<FakeCustody>) -> Custody {
    Custody {
        identity: identity(),
        authority: authority as Arc<dyn WriterAuthority>,
    }
}

pub fn options(engine: EngineChoice) -> Options {
    Options {
        engine,
        clock: Arc::new(FixedClock(CREATION_AT)),
        testing: Default::default(),
        before_final_checks: None,
    }
}

impl Office {
    /// A new HQ in a temporary folder that lives as long as the office.
    pub fn for_test(spec: TestOffice) -> Office {
        Self::for_test_with_clock(spec, Arc::new(FixedClock(CREATION_AT)))
    }

    /// A temporary test office with an explicitly controlled clock.
    pub fn for_test_with_clock(spec: TestOffice, clock: Arc<dyn Clock>) -> Office {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let root = dir.path().canonicalize().expect("a real path");
        let mut opts = options(spec.engine);
        opts.clock = clock;
        let (mut office, ..) = Self::for_test_in_with_options(&root, opts);
        office._test_root = Some(dir);
        office
    }

    /// Like [`Self::for_test`], rooted in a caller-owned directory and returning the
    /// `(DataRoots, Custody, Key)` needed to reopen it via [`Office::open_with`] and [`options`].
    pub fn for_test_in(root: &Path, spec: TestOffice) -> (Office, DataRoots, Custody, Key) {
        Self::for_test_in_with_options(root, options(spec.engine))
    }

    fn for_test_in_with_options(root: &Path, opts: Options) -> (Office, DataRoots, Custody, Key) {
        let (folder, roots) = places(root);
        let (new, binding) = request();
        let custody = custody(Arc::new(FakeCustody::new()));
        let key = Key::from_bytes([7; 32]);
        let office = Office::provision_with(
            folder,
            &new,
            Some(key.clone()),
            &binding,
            roots.clone(),
            custody.clone(),
            |prior| prior.map_or_else(|| record(CA_SEED), Ok),
            opts,
        )
        .expect("a test office");
        (office, roots, custody, key)
    }

    /// Like [`Self::for_test`], but provisions a real P-256 Org CA signing key wrapped under the
    /// office secrets key (matching production `hq_creation::prepare`) for mTLS/federation tests.
    pub fn for_test_with_real_ca(spec: TestOffice) -> Office {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let root = dir.path().canonicalize().expect("a real path");
        let (mut office, _, _, _) = Self::for_test_with_real_ca_in(&root, spec);
        office._test_root = Some(dir);
        office
    }

    /// Like [`Self::for_test_with_real_ca`], rooted in a caller-owned directory and returning the
    /// `(DataRoots, Custody, Key)` needed to reopen the HQ via `Office::open_as_owner` in tests.
    pub fn for_test_with_real_ca_in(
        root: &Path,
        spec: TestOffice,
    ) -> (Office, DataRoots, Custody, Key) {
        let (folder, roots) = places(root);
        let (new, binding) = request();
        let custody = custody(Arc::new(FakeCustody::new()));
        let key = Key::from_bytes([7; 32]);
        let key_for_wrap = key.clone();
        let org_id = new.org_id.clone();
        let office_id = new.office_id.clone();
        let mut opts = options(spec.engine);
        opts.clock = Arc::new(org_store::SystemClock);
        let office = Office::provision_with(
            folder,
            &new,
            Some(key.clone()),
            &binding,
            roots.clone(),
            custody.clone(),
            move |prior| {
                if let Some(p) = prior {
                    return Ok(p);
                }
                let ca = org_pki::SigningKey::generate().expect("generate CA key");
                let pub_key = ca.public_key();
                let pkg = crate::office_local::testkit::package(
                    &org_store::Id::parse(&org_id).unwrap(),
                    &pub_key,
                    CA_SEED,
                );
                let wrapped = org_pki::wrap::wrap(
                    key_for_wrap.expose_bytes(),
                    &org_pki::wrap::WrapBinding {
                        organization_id: &org_id,
                        office_id: &office_id,
                        purpose: org_pki::wrap::WrapPurpose::OrganizationCa,
                    },
                    ca.local_der(),
                )
                .expect("wrap CA key");
                LocalRecord::new(org_id, OPERATION.into(), pub_key, pkg, wrapped)
            },
            opts,
        )
        .expect("a real-CA test office");
        (office, roots, custody, key)
    }
}

/// A satellite office for tests outside this crate (`TASK-203`): provisioned on its own
/// temporary roots with a fresh Org CA and a certificate issued from it (no HQ runs), plus
/// what reopening it needs. Its organization state is empty until a test replicates some.
pub struct TestSatellite {
    pub office: Office,
    /// The HQ office the satellite is bound to.
    pub hq_office_id: String,
    engine: EngineChoice,
    folder: std::path::PathBuf,
    roots: DataRoots,
    custody: Custody,
    key: Key,
    _dir: tempfile::TempDir,
}

impl TestSatellite {
    pub fn new() -> Self {
        Self::joined_to(
            "0195a000-0000-7000-8000-0000000000e1",
            "0195a000-0000-7000-8000-0000000000e3",
        )
    }

    /// A satellite of the organization `org` whose HQ is the office `hq`, so an HQ test
    /// office's replicated `state/` applies onto it. Runs on `EngineChoice::Memory` by default
    /// (matching [`TestOffice::default`]); use [`Self::joined_to_with_engine`] to select SQLite.
    pub fn joined_to(org: &str, hq: &str) -> Self {
        Self::joined_to_with_engine(org, hq, EngineChoice::Memory)
    }

    /// Like [`Self::joined_to`], selecting the storage engine explicitly.
    pub fn joined_to_with_engine(org: &str, hq: &str, engine: EngineChoice) -> Self {
        use org_pki::cert::{
            build_org_ca_cert, issue_satellite_cert_from_pubkey, sign_satellite_key_pop,
            IssueSatelliteCertParams,
        };
        const SATELLITE: &str = "0195a000-0000-7000-8000-0000000000e2";
        const INVITATION: &str = "0195a000-0000-7000-8000-0000000000e4";
        let id = |text: &str| org_store::Id::parse(text).expect("a test id");
        let dir = tempfile::tempdir().expect("a temporary directory");
        let root = dir.path().canonicalize().expect("a real path");
        let folder = root.join("home/offices").join(SATELLITE);
        let data = root.join("data").join(org);
        let roots = DataRoots {
            durable: data.join("durable"),
            runtime: data.join("runtime"),
        };
        for made in [&roots.durable, &roots.runtime] {
            std::fs::create_dir_all(made).expect("a data root");
        }
        let custody = Custody {
            identity: org_store::OfficeIdentity {
                instance_id: id("0195a000-0000-7000-8000-0000000000e5"),
                organization_id: id(org),
                office_id: id(SATELLITE),
                journal_incarnation: id("0195a000-0000-7000-8000-0000000000e6"),
                writer_epoch: 1,
                machine_id: id("0195a000-0000-7000-8000-0000000000e7"),
            },
            authority: Arc::new(FakeCustody::new()) as Arc<dyn WriterAuthority>,
        };
        let now_unix = (org_store::Clock::now(&org_store::SystemClock).0 / 1000) as i64;
        let ca_key = org_pki::SigningKey::generate().expect("a CA key");
        let ca = build_org_ca_cert(&ca_key, org, now_unix).expect("a CA certificate");
        let tls = org_pki::SigningKey::generate().expect("a satellite key");
        let pop = sign_satellite_key_pop(&tls, org, SATELLITE, INVITATION).expect("a proof");
        let cert = issue_satellite_cert_from_pubkey(
            &ca_key,
            &ca.cert_der,
            &IssueSatelliteCertParams {
                org_id: org,
                office_id: SATELLITE,
                invitation_id: INVITATION,
                subject_pub_key_uncompressed: &tls.public_key(),
                pop_signature_der: &pop,
                now_unix,
                validity_days: 365,
            },
        )
        .expect("a satellite certificate");
        let key = Key::from_bytes([0x5a; 32]);
        let mut opts = options(engine.clone());
        opts.clock = Arc::new(org_store::SystemClock);
        let office = Office::provision_satellite_with(
            folder.clone(),
            super::SatelliteProvisionSpec {
                new: NewOffice {
                    office_id: SATELLITE.into(),
                    office_name: "Test Satellite".into(),
                    role: OfficeRole::Satellite,
                    org_id: org.into(),
                    org_name: "Acme".into(),
                },
                operation_id: "0195a000-0000-7000-8000-0000000000e8".into(),
                hq_office_id: hq.into(),
                hq_addresses: vec!["127.0.0.1:9443".into()],
                epoch: 1,
                ca_cert_der: ca.cert_der,
                office_cert_der: cert.cert_der,
                office_key_der: org_pki::Zeroizing::new(tls.local_der().to_vec()),
            },
            key.clone(),
            roots.clone(),
            custody.clone(),
            opts,
            true,
        )
        .expect("a test satellite");
        Self {
            office,
            hq_office_id: hq.into(),
            engine,
            folder,
            roots,
            custody,
            key,
            _dir: dir,
        }
    }

    /// Closes the satellite, deletes its runtime root and opens it again, so every
    /// projection is rebuilt from the durable root.
    pub fn rebuilt(self) -> Self {
        let Self {
            office,
            hq_office_id,
            engine,
            folder,
            roots,
            custody,
            key,
            _dir,
        } = self;
        office.close().expect("the satellite closes");
        std::fs::remove_dir_all(&roots.runtime).expect("the runtime root goes");
        std::fs::create_dir_all(&roots.runtime).expect("a fresh runtime root");
        let instance = custody.identity.instance_id.to_string();
        let mut opts = options(engine.clone());
        opts.clock = Arc::new(org_store::SystemClock);
        let office = Office::open_with(
            folder.clone(),
            Some(key.clone()),
            &instance,
            roots.clone(),
            custody.clone(),
            opts,
        )
        .expect("the satellite reopens");
        Self {
            office,
            hq_office_id,
            engine,
            folder,
            roots,
            custody,
            key,
            _dir,
        }
    }
}

impl Default for TestSatellite {
    fn default() -> Self {
        Self::new()
    }
}

/// Removes the built-in Chief of Staff's profile, as an organization created before
/// `TASK-80.1` lacks it (the shape the HQ-open bootstrap migrates).
struct ForgetChiefOfStaff {
    path: org_store::DurablePath,
    operation_id: org_store::Id,
}

impl crate::store::open::StoreOp for ForgetChiefOfStaff {
    type Out = Result<(), org_store::StoreError>;

    fn run<E: crate::store::open::OfficeEngine>(self, store: &org_store::Store<E>) -> Self::Out {
        let operation = org_store::Operation {
            id: self.operation_id,
            kind: "organization.test_remove_chief_of_staff",
            actor: org_store::Actor::System,
            fingerprint: org_store::Sha256::of(self.path.as_str().as_bytes()),
        };
        store
            .submit(Some(operation), true, move |uow| {
                let generation = uow.next(org_store::Stream::Organization)?;
                Ok(org_store::Change::new(org_store::Ack::Durable)
                    .remove(self.path.clone())
                    .reply(
                        serde_json::to_vec(&serde_json::json!({"generation": generation})).unwrap(),
                    ))
            })
            .map(|_| ())
    }
}

/// Reads the chain of parents of a team, from its top-level team.
struct TeamChainOf(org_store::Id);

impl crate::store::open::ReadOp for TeamChainOf {
    type Out = Option<Vec<org_store::Id>>;

    fn read<S: crate::tasks::ports::TasksRead>(
        self,
        read: &S,
    ) -> Result<Self::Out, org_store::StoreError> {
        Ok(read.team_chain(&self.0)?)
    }
}

impl Office {
    /// Test-only: forgets the organization's built-in Chief of Staff, as an organization
    /// created before `TASK-80.1` never had her. The open-time bootstrap
    /// ([`Office::ensure_chief_of_staff`]) provisions her again.
    pub fn forget_chief_of_staff_for_test(&self) -> Result<(), OfficeError> {
        let Some(tess) = self.chief_of_staff()? else {
            return Ok(());
        };
        let chain = self
            .store
            .read(TeamChainOf(tess.home_team_id.clone()))
            .map_err(super::storage)?
            .0
            .ok_or(OfficeError::Invalid("her team has no chain"))?;
        let path = crate::organization::records::employee_path(&chain, tess.kind, &tess.id)
            .map_err(super::storage)?;
        self.store
            .run(ForgetChiefOfStaff {
                path,
                operation_id: self.mint_id(),
            })
            .map_err(super::storage)
    }
}
