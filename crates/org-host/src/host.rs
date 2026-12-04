//! The running host ([`Host`]): composed by its start, stopped by its shutdown.

use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;
use std::sync::Arc;

use org_platform_host::credentials::ReleaseRoot;

use crate::broadcast::Broadcast;
use crate::config::{harden, Config};
use crate::control_listener::{self, BindError, Listener};
use crate::error::HostError;
use crate::home::{HostLock, Layout};
use crate::local_domain::{LocalDomainController, WebSwapTemplate};
use crate::offices::Offices;
use crate::ports::HostPorts;
use crate::service::Service;
use crate::startup::{
    instance_error, maybe_init_local_authless, startup_app_policy, startup_authentication,
    startup_catalog, startup_keys, startup_listener, startup_protected_services,
    startup_server_check, startup_web, startup_web_tls, ProtectedServices,
};
use crate::supervisor::{Supervisor, SupervisorConfig};
use crate::{host_log, host_secrets, instance, provisioning, recovery, release, THREAD_END_MARGIN};

#[cfg(all(feature = "test-support", debug_assertions))]
use crate::writer;

/// Temporary test entry for the private bootstrap while setup's CLI is gated.
#[cfg(all(feature = "test-support", debug_assertions))]
pub fn start_instance_for_test_with_ports(
    config: Config,
    locator: &Path,
    user_temp: &Path,
    name: Option<&str>,
    root: &Path,
    ports: HostPorts,
) -> Result<Host, HostError> {
    let registry =
        instance::registry::Registry::open(locator, user_temp).map_err(instance_error)?;
    Host::start_instance_with_ports(config, &registry, name, root, ports)
}

/// A running host. [`Host::shutdown`] (or dropping it) stops it.
pub struct Host {
    pub(crate) _runtime_release: Option<release::RuntimeRelease>,
    pub(crate) layout: Layout,
    pub(crate) offices: Arc<Offices>,
    pub(crate) listener: Option<Listener>,
    pub(crate) lock: Option<HostLock>,
    pub(crate) instance: Option<Arc<instance::registry::Instance>>,
    pub(crate) authentication_lifecycle: Option<crate::authentication::Lifecycle>,
    pub(crate) local_domain: Arc<LocalDomainController>,
    pub(crate) service: Arc<Service>,
    /// Organization creation, kept to end its threads when the host stops.
    pub(crate) creating: Option<Arc<provisioning::Provisioning>>,
    #[cfg(all(feature = "test-support", debug_assertions))]
    pub(crate) writers: Option<Arc<writer::Writers>>,
    /// How long the servers get to exit when the host stops.
    pub(crate) shutdown_grace: std::time::Duration,
}

impl Host {
    /// Starts the host: chooses its key store, checks the socket paths fit, makes the office
    /// home owner-only, takes `host.lock` and binds `host.sock`. This legacy entry has no
    /// registered instance: it starts and discards no office server, logs that setup must run
    /// first and refuses every valid `host.sock` request. Registered
    /// entry points serve only hello and count-only status, with hello required first.
    pub fn start(config: Config) -> Result<Self, HostError> {
        Self::start_with_ports(config, HostPorts::default())
    }

    /// Starts an unregistered host with caller-supplied key custody.
    ///
    /// Unregistered hosts have no instance registry; passing `ports.store`, `ports.store_opener`,
    /// or `ports.secrets` fails closed here — use [`Host::start_registered_with_ports`] to boot
    /// a registered instance with injected persistence or secret custody ports.
    pub fn start_with_ports(config: Config, ports: HostPorts) -> Result<Self, HostError> {
        if ports.store.is_some() || ports.store_opener.is_some() || ports.secrets.is_some() {
            return Err(HostError::Io {
                context: "starting unregistered host with injected ports",
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "injected HostStore, HostStoreOpener, or HostSecrets require Host::start_registered_with_ports",
                ),
            });
        }
        Self::start_with(config, None, None, None, ports)
    }

    /// Private composition entry for the matching debug test-support adapter.
    #[cfg(all(feature = "test-support", debug_assertions))]
    fn start_instance_with_ports(
        config: Config,
        registry: &instance::registry::Registry,
        name: Option<&str>,
        root: &Path,
        ports: HostPorts,
    ) -> Result<Self, HostError> {
        registry.restore_temp_folders().map_err(instance_error)?;
        let instance = registry.reserve(name, root).map_err(instance_error)?;
        Self::start_prepared_with_ports(config, Some(instance), None, ports)
    }

    #[cfg(all(feature = "test-support", debug_assertions))]
    pub(crate) fn start_prepared_with_ports(
        config: Config,
        instance: Option<instance::registry::Instance>,
        prepared: Option<(HostLock, Arc<dyn host_secrets::HostSecrets>)>,
        ports: HostPorts,
    ) -> Result<Self, HostError> {
        Self::start_with(config, instance, prepared, None, ports)
    }

    /// The composition. `release_directory` is the credential directory a registered start
    /// opened, where this system keeps a host's secrets in one and the setup record names it
    /// (in every build): the office keys are opened below it, and each view keeps it locked
    /// for as long as the view lives.
    pub(super) fn start_with(
        mut config: Config,
        instance: Option<instance::registry::Instance>,
        prepared: Option<(HostLock, Arc<dyn host_secrets::HostSecrets>)>,
        release_directory: Option<ReleaseRoot>,
        ports: HostPorts,
    ) -> Result<Self, HostError> {
        let HostPorts {
            store: injected_store,
            store_opener,
            secrets: injected_secrets,
            keys: injected_keys,
        } = ports;
        harden()?;
        if instance.is_some() {
            let has_injected_custody =
                injected_keys.is_some() && (injected_secrets.is_some() || prepared.is_some());
            config.admit_runtime_with(release_directory.is_some() || has_injected_custody)?;
        }
        let layout = match &instance {
            Some(instance) => {
                let paths = instance.prepare_layout().map_err(instance_error)?;
                config.home = paths.office_home;
                Layout::with_runtime(&config.home, instance.temp_folder())
            }
            None => Layout::new(&config.home),
        };

        if !config.home.is_absolute() {
            return Err(HostError::RelativeHome { path: config.home });
        }
        let app = startup_app_policy(&config, instance.is_some())?;
        // Before anything is made on disk or started: no office runs without its key store.
        #[cfg(debug_assertions)]
        let dev_key_dir = config.dev_key_dir.as_deref();
        #[cfg(not(debug_assertions))]
        let dev_key_dir = None;
        let keys = startup_keys(
            &config,
            &instance,
            dev_key_dir,
            release_directory.as_ref(),
            injected_keys,
        )?;
        layout.check_socket_paths()?;
        layout.prepare()?;
        let (held, prepared_custody) = prepared.unzip();
        let mut custody = injected_secrets.or(prepared_custody);
        let lock = match held {
            Some(lock) => lock,
            None => HostLock::acquire(&layout)?,
        };
        // Decided only by the host that holds the home.
        // With an instance, either the key store is scoped by ID or the release directory
        // was opened with a verified instance binding. An unregistered host cannot judge
        // which keys are orphans.
        let sweep_orphans = instance.is_some();
        let server_check = startup_server_check(&config)?;
        let io = |context| move |source| HostError::Io { context, source };
        let authentication = startup_authentication(
            &layout,
            &instance,
            &mut custody,
            injected_store,
            store_opener,
            dev_key_dir,
            release_directory.as_ref(),
        )?;
        // From here on the views hold the credential directory: this handle is not needed
        // again and goes when the composition returns.
        let authentication_lifecycle = authentication
            .as_ref()
            .map(crate::authentication::Lifecycle::start)
            .transpose()
            .map_err(io("starting session lifecycle"))?;
        // Before any office or web process starts: an `https` instance whose pair cannot be
        // served and may not be made again does not start.
        let web_tls = startup_web_tls(&instance, &authentication, config.supplied_tls.take())?;
        // An unregistered host starts and discards no office server: setup must run first.
        let (catalog, protected_offices, unfinished) = match &instance {
            Some(_) => startup_catalog(&layout, &authentication)?,
            None => {
                host_log::log(
                    "no registered instance on this host: setup must run first; no office \
                     server is started or discarded",
                );
                Default::default()
            }
        };
        // Bound first, so nothing has started when binding fails; clients that connect before
        // the listener starts (moments later) wait in the backlog.
        let bound = control_listener::bind(&layout.host_socket).map_err(|e| match e {
            BindError::NotASocket => HostError::SocketInTheWay {
                path: layout.host_socket.clone(),
            },
            BindError::Io(source) => HostError::Io {
                context: "binding host.sock",
                source,
            },
        })?;

        let supervisor_config = SupervisorConfig {
            program: config.server_program.clone(),
            home: layout.home.clone(),
            runtime_dir: Some(layout.run.clone()),
            logs_dir: layout.logs.clone(),
            log_max_bytes: config.log_max_bytes,
            timings: config.timings.clone(),
            keys: Arc::clone(&keys),
            server_check: Arc::new(server_check),
            sweep_orphans,
            federation: config.federation.clone(),
        };
        let supervisor = match &instance {
            Some(instance) => Supervisor::new(supervisor_config, instance.id()),
            None => Supervisor::unregistered(supervisor_config),
        }
        .with_protected_offices(protected_offices);
        let ProtectedServices {
            writers,
            supervisor,
            provisioning,
        } = startup_protected_services(&instance, &authentication, supervisor, &keys, &layout)?;
        #[cfg(not(all(feature = "test-support", debug_assertions)))]
        let _ = writers;
        let broadcast = Arc::new(Broadcast::default());
        let offices = Offices::start(
            &layout.home,
            catalog,
            unfinished,
            supervisor,
            Arc::clone(&broadcast),
            &config.timings,
        );

        let gateway_state = Arc::new(std::sync::Mutex::new(
            org_host_control::WebState::NotConfigured,
        ));
        let web_config = startup_web(&config, &instance, &layout, dev_key_dir, web_tls.clone())?;
        let recovery = match (&instance, &authentication) {
            (Some(instance), Some(authentication)) => Some(Arc::new(recovery::Recovery::new(
                Arc::clone(authentication),
                Arc::clone(&offices),
                Arc::clone(&broadcast),
                instance.id(),
                app,
            ))),
            _ => None,
        };
        let active_listen = instance.as_ref().and_then(|i| i.browser().ok().flatten());
        let legacy_listen = instance
            .as_ref()
            .and_then(|i| i.legacy_browser().ok().flatten());
        let browser_origin = active_listen
            .as_ref()
            .map(|l| l.origin().as_str().to_owned());
        maybe_init_local_authless(instance.as_ref(), authentication.as_ref());
        let instance = instance.map(Arc::new);
        let creating = provisioning.clone();
        let state_dir = instance
            .as_ref()
            .map(|i| i.locator_dir().join("local-ingress"))
            .unwrap_or_else(|| layout.home.join("local-ingress"));
        let local_domain = Arc::new(LocalDomainController::new(
            &layout.run,
            state_dir,
            instance
                .as_ref()
                .map(|i| i.id().to_owned())
                .unwrap_or_default(),
            org_local_ingress::instance_route_slug(instance.as_ref().map(|i| i.name()))
                .unwrap_or_else(|_| org_local_ingress::DEFAULT_HQ_SLUG.to_owned()),
        ));
        let service = Arc::new(
            Service::new(
                Arc::clone(&offices),
                broadcast,
                instance.as_ref().map(|i| i.id().to_owned()),
            )
            .with_authentication(authentication)
            .with_provisioning(provisioning)
            .with_recovery(recovery)
            .with_web_tls(web_tls.clone())
            .with_active_listen(active_listen.clone())
            .with_instance(instance.clone())
            .with_browser_origin(browser_origin)
            .with_web_state(Arc::clone(&gateway_state)),
        );
        service.install_local_domain(Arc::clone(&local_domain));
        let web_template = web_config.map(|cfg| {
            let announcing = Arc::downgrade(&service);
            let retrying = Arc::downgrade(&service);
            let swapping = Arc::downgrade(&service);
            let reading_tls = Arc::downgrade(&service);
            WebSwapTemplate {
                program: cfg.program,
                instance: cfg.instance,
                runtime: cfg.runtime,
                check: cfg.check,
                critical_paths: cfg.critical_paths,
                release: cfg.release,
                gateway_state: Arc::clone(&gateway_state),
                handler: Arc::clone(&service) as Arc<dyn control_listener::Handler>,
                eligible: service.web_eligibility(),
                on_tls_renew: Arc::new(move || {
                    if let Some(svc) = announcing.upgrade() {
                        svc.announce_tls_renewal();
                    }
                }),
                on_renewal_kept: Arc::new(move |_| {
                    if let Some(svc) = retrying.upgrade() {
                        svc.schedule_tls_renewal_retry();
                    }
                }),
                on_listen_swapped: Arc::new(move |listen, tls| {
                    if let Some(svc) = swapping.upgrade() {
                        svc.apply_live_listen_swap(listen, tls);
                    }
                }),
                current_tls: Arc::new(move || reading_tls.upgrade().and_then(|svc| svc.web_tls())),
            }
        });
        let listener = startup_listener(bound, &service, &offices, config.max_connections)?;
        // A create that reserved its identity before the host last stopped continues now,
        // with no client asking; later ones start from the browser's request. This follows
        // the last step of the start that can fail: a start that is refused has started no
        // creation thread, so none outlives the refusal. Until this line a create or a
        // lookup that arrives on the new listener is answered `unavailable` and asked again.
        if let Some(provisioning) = &creating {
            provisioning.start(Arc::clone(&offices) as Arc<dyn provisioning::Hq>);
        }
        let held = config
            .browser_listener
            .take()
            .and_then(|listener| listener.take());
        local_domain
            .start_initial(web_template, active_listen, legacy_listen, web_tls, held)
            .map_err(io("starting the browser web supervisor"))?;
        Ok(Self {
            _runtime_release: config.runtime_release,
            layout,
            offices,
            listener: Some(listener),
            lock: Some(lock),
            instance,
            authentication_lifecycle,
            local_domain,
            service,
            creating,
            #[cfg(all(feature = "test-support", debug_assertions))]
            writers,
            shutdown_grace: config.timings.shutdown_grace,
        })
    }

    #[cfg(all(feature = "test-support", debug_assertions))]
    pub(crate) fn close_writer_channel_for_test(&self, office: &str) -> bool {
        self.writers
            .as_ref()
            .is_some_and(|w| w.close_channel_for_test(office))
    }

    /// The office home this host serves.
    pub fn home(&self) -> &Path {
        &self.layout.home
    }

    /// Whether the web process is serving: host authentication is present, HQ is
    /// Active and an admitted web process's control connection is live.
    pub fn web_ready(&self) -> bool {
        self.service.web_ready()
    }

    /// `host.sock`, where clients connect.
    pub fn socket_path(&self) -> &Path {
        &self.layout.host_socket
    }

    /// Stops accepting, stops every office server (stdin closed, then SIGKILL after the grace
    /// period), removes `host.sock` and releases `host.lock`.
    ///
    /// The stop is bounded from the moment it is asked for: every wait in it ends by one
    /// deadline fixed then, the servers' grace period, or a margin after it
    /// ([`THREAD_END_MARGIN`], the supervisor's for its short runs, provisioning's for its
    /// creation threads), whatever a server, the web process or a request does.
    pub fn shutdown(self) {
        self.shutdown_from(std::time::Instant::now());
    }

    /// [`Host::shutdown`] of a stop asked for at `asked`, which may be before this host
    /// finished starting (a signal taken while it started): the stop's deadline is fixed from
    /// then, so it ends as it would have had the host been running when it was asked for.
    /// Every wait of a stop asked for longer ago than [`Timings::stop_ends_within`](crate::Timings::stop_ends_within) ends at
    /// once: its servers are killed without a grace.
    pub fn shutdown_from(mut self, asked: std::time::Instant) {
        self.stop(asked);
    }

    fn stop(&mut self, asked: std::time::Instant) {
        let Some(mut listener) = self.listener.take() else {
            return;
        };
        let deadline = asked + self.shutdown_grace;
        let until = deadline + THREAD_END_MARGIN;
        listener.close();
        // Its start or its run ends at once: the control connection (and its sessions)
        // closes, and the web process is killed and reaped.
        self.local_domain.stop_web();
        // No creation attempt starts from here on, and none records a link.
        if let Some(creating) = &self.creating {
            creating.halt();
        }
        // Before joining the listener and the web process's connection: a create still
        // running answers as soon as the supervisor stops its server.
        self.offices.shutdown_by(deadline, until);
        self.local_domain.join_by(until);
        if !listener.join_by(until) {
            host_log::log("a request on host.sock did not end with the host");
        }
        // Nothing of a create writes custody or the registry after this, unless it is
        // logged that a creation did not end.
        if let Some(creating) = self.creating.take() {
            creating.stop_by(deadline);
        }
        if let Some(lifecycle) = self.authentication_lifecycle.take() {
            if !lifecycle.join_by(until) {
                host_log::log("the session expiry did not end with the host");
            }
        }
        if let Ok(meta) = fs::symlink_metadata(&self.layout.host_socket) {
            if meta.file_type().is_socket() {
                let _ = fs::remove_file(&self.layout.host_socket);
            }
        }
        self.lock.take();
        self.instance.take();
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop(std::time::Instant::now());
    }
}
