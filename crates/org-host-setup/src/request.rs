//! What the person asked setup for: the request, its default ports and the strict
//! configuration file of non-interactive setup.

use std::ffi::OsString;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};

use org_host::instance::setup::FederationConfig;
use org_host::instance::setup::{Configured, Input, Record, Service, SuppliedTls};
use org_host_control::listen::{ipv6_whatwg, ListenConfig, ListenOrigin, OriginScheme};

/// The port of the `default` instance; named instances take the first free one after it.
pub const DEFAULT_PORT: u16 = 7420;

/// Where the search for a named instance's port starts. Production composition always
/// passes this; only a test-support build may pass another base ([`Request::named_port_base`]).
pub const NAMED_PORT_BASE: u16 = DEFAULT_PORT + 1;

/// Asked once, on the first run only, with the default address; `Ok(None)` accepts it.
pub type PortPrompt<'a> = &'a mut dyn FnMut(&str) -> Result<Option<u16>, String>;

/// What the person asked for.
pub struct Request<'a> {
    pub name: Option<String>,
    /// `--port`; without it the default is offered to `prompt` (if any) and then used.
    pub port: Option<u16>,
    pub prompt: Option<PortPrompt<'a>>,
    /// The first port tried for a named instance without `--port`: [`NAMED_PORT_BASE`],
    /// except in a test-support build whose tests keep away from the ports of other
    /// programs on the machine.
    pub named_port_base: u16,
    /// The service program (`agentic-org` itself) and its explicit environment.
    pub program: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    /// Whether `out` is a terminal. The one-time link is printed only to a terminal.
    pub terminal: bool,
    /// A development build's key folder, which the service is given
    /// (`ORG_OFFICE_DEV_KEY_DIR`), absolute: where its host keeps its keys when the record
    /// names no credential directory (macOS). Setup makes it before it registers the
    /// service, and a development build's registered service without one is refused before
    /// anything is saved (X5 review V-a). Unused by a release build and in the foreground
    /// mode, whose host makes its own.
    pub development_keys: Option<PathBuf>,
    /// Non-interactive setup: the whole input comes from a file, nothing is asked, `port`
    /// and `prompt` are not used, and no link is asked for or printed (ADR-0022, UX §4a.2).
    pub configuration: Option<Configuration>,
    /// Optional remote/custom HTTPS browser bind from CLI flags (`--remote` / `--bind <IP:port>`
    /// with optional `--origin`, `--tls-cert`, `--tls-key`). Unused when `configuration` is `Some`.
    pub remote_bind: Option<RemoteBind>,
    /// Optional HQ mTLS federation listener configuration for interactive/flag setup
    /// (`--accept-satellites` / `--federation-bind` / `--federation-advertise`). Unused when
    /// `configuration` is `Some`.
    pub federation: Option<FederationConfig>,
}

/// Validated remote/custom HTTPS listener requested via CLI flags (`--remote` or `--bind`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBind {
    pub listen: ListenConfig,
    pub tls: Option<SuppliedTls>,
}

impl RemoteBind {
    /// Parses `--bind <IP:port>` (or `--remote` = `0.0.0.0:7420`), optional `--origin <https://...>`,
    /// and optional paired `--tls-cert` / `--tls-key` into a validated HTTPS [`ListenConfig`].
    pub fn parse(
        bind: &str,
        origin: Option<&str>,
        tls_cert: Option<&Path>,
        tls_key: Option<&Path>,
    ) -> Result<Self, String> {
        Self::parse_with_ip_probe(bind, origin, tls_cert, tls_key, |prefer_ipv6| {
            detect_primary_non_loopback_ip_for(prefer_ipv6)
        })
    }

    pub(crate) fn parse_with_ip_probe(
        bind: &str,
        origin: Option<&str>,
        tls_cert: Option<&Path>,
        tls_key: Option<&Path>,
        primary_ip: impl FnOnce(bool) -> Option<IpAddr>,
    ) -> Result<Self, String> {
        let addr: SocketAddr = bind.trim().parse().map_err(|_| {
            format!(
                "--bind must be an IP:port socket address (for example 0.0.0.0:7420 or [::]:7420), \
                 not {bind:?}"
            )
        })?;
        if addr.port() == 0 {
            return Err("--bind port must be from 1 to 65535".to_owned());
        }
        let tls = match (tls_cert, tls_key) {
            (None, None) => None,
            (Some(_), None) | (None, Some(_)) => {
                return Err("--tls-cert and --tls-key must be provided together".to_owned());
            }
            (Some(cert), Some(key)) => Some(SuppliedTls {
                cert: absolutize_cli_path(cert)?,
                key: absolutize_cli_path(key)?,
            }),
        };
        let origin_str = match origin {
            Some(raw) => {
                let parsed = ListenOrigin::parse(raw.trim())
                    .map_err(|why| format!("--origin must be a valid https:// origin ({why})"))?;
                if parsed.scheme() != OriginScheme::Https {
                    return Err("--origin with --remote or --bind must use https://".to_owned());
                }
                parsed.as_str().to_owned()
            }
            None => default_https_origin(addr, primary_ip)?,
        };
        let listen: ListenConfig = serde_json::from_value(serde_json::json!({
            "address": addr.ip().to_string(),
            "port": addr.port(),
            "scheme": "https",
            "origin": origin_str,
            "hsts": "off"
        }))
        .map_err(|e| format!("invalid remote HTTPS listen configuration: {e}"))?;
        if !addr.ip().is_loopback() && listen.allows_local_authless() {
            return Err("off-loopback --bind must require authentication".to_owned());
        }
        Ok(Self { listen, tls })
    }
}

fn absolutize_cli_path(path: &Path) -> Result<PathBuf, String> {
    use std::path::Component;
    if path.as_os_str().is_empty() {
        return Err("TLS certificate/key path cannot be empty".to_owned());
    }
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let cwd = std::env::current_dir()
            .map_err(|e| format!("resolving relative path {}: {e}", path.display()))?;
        cwd.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::Prefix(p) => normalized.push(p.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!(
                    "TLS certificate/key path {} must not contain `..` components",
                    path.display()
                ));
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Ok(normalized)
}

fn default_https_origin(
    addr: SocketAddr,
    primary_ip: impl FnOnce(bool) -> Option<IpAddr>,
) -> Result<String, String> {
    let host_ip = if addr.ip().is_unspecified() {
        primary_ip(addr.is_ipv6()).ok_or_else(|| {
            format!(
                "could not detect a non-loopback IP for --bind {addr}; pass --origin \
                 https://<host>:{}",
                addr.port()
            )
        })?
    } else {
        addr.ip()
    };
    let host = match host_ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{}]", ipv6_whatwg(&v6)),
    };
    Ok(if addr.port() == 443 {
        format!("https://{host}")
    } else {
        format!("https://{host}:{}", addr.port())
    })
}

/// Best-effort kernel routing-table probe returning a non-loopback IP address compatible with
/// the socket family (`prefer_ipv6 == false` probes strictly IPv4 so `0.0.0.0` never infers an
/// unreachable IPv6 origin; `prefer_ipv6 == true` probes IPv6 first, then dual-stack IPv4).
pub(crate) fn detect_primary_non_loopback_ip_for(prefer_ipv6: bool) -> Option<IpAddr> {
    let probes: &[(&str, &str)] = if prefer_ipv6 {
        &[
            ("[::]:0", "[2606:4700:4700::1111]:80"),
            ("0.0.0.0:0", "1.1.1.1:80"),
        ]
    } else {
        &[("0.0.0.0:0", "1.1.1.1:80")]
    };
    for &(bind_addr, remote_addr) in probes {
        let Ok(sock) = UdpSocket::bind(bind_addr) else {
            continue;
        };
        if sock.connect(remote_addr).is_err() {
            continue;
        }
        if let Ok(local) = sock.local_addr() {
            let ip = local.ip();
            if !ip.is_loopback() && !ip.is_unspecified() {
                return Some(ip);
            }
        }
    }
    None
}

/// The configuration of non-interactive, offline setup (`setup --non-interactive --config
/// <file>`, `serve --setup <file>`): the setup record's own input, read from a strict JSON
/// file. See [`configuration`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configuration(pub(super) Configured);

/// A configuration of `input` alone: no supplied pair.
#[cfg(test)]
impl From<Input> for Configuration {
    fn from(input: Input) -> Self {
        Configuration(Configured { input, tls: None })
    }
}

impl Configuration {
    /// Whether the instance runs in the foreground, with nothing registered.
    pub fn foreground(&self) -> bool {
        self.0.input.service == Service::Foreground
    }
}

/// Reads the setup configuration at `path`: one JSON object, version 1, strict (an
/// unknown or repeated property is refused), at most 64 KiB. Its properties:
///
/// - `version`: `1`.
/// - `service`: `"registered"` (the account's service manager) or `"foreground"` (nothing
///   is registered; whoever runs `agentic-org serve --setup` is the supervisor).
/// - `root`: the instance's data folder, absolute.
/// - `credentials`: the directory that holds the host's secrets, absolute. Required with
///   `foreground` on a system that keeps them in a directory (Linux), where it must be a
///   mounted volume that setup never makes; refused on a system that keeps them in the
///   Keychain.
/// - `listen`: `address`, `port`, `scheme`, `origin` and `hsts` (`"off"`, `"on"`,
///   `"clear"`), as the instance stores them. `scheme` is `"http_loopback"` (plain HTTP on
///   exactly `127.0.0.1` or `::1`) or `"http_published"`: plain HTTP on an
///   address that is not loopback, with `127.0.0.1` as the origin's host, accepted only with `"service": "foreground"` (a container whose port the
///   runtime publishes on the Docker host's loopback). It is never implied: `http_loopback`
///   with another address is refused. `"https"` serves TLS on any address, with a
///   certificate the instance makes for the origin's host at its first start.
/// - `tls` (with `https` only): `{"cert": <path>, "key": <path>}`, the absolute paths of a PEM
///   certificate chain (leaf first) and its unencrypted key, supplied instead of the
///   instance's own certificate. Setup reads and verifies them before it saves anything
///   (the key is the leaf's, the leaf is valid now and names the origin's host); the host
///   imports the pair into its secrets at its first start.
///
/// Nothing is created or changed by reading it. It must be a regular file: anything else (a
/// FIFO, a device, a directory) is refused when it is opened, without waiting for a writer,
/// so that a stop signal that arrives meanwhile is not held up behind it.
pub fn configuration(path: &Path) -> Result<Configuration, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let shown = path.display();
    let mut bytes = Vec::new();
    std::fs::OpenOptions::new()
        .read(true)
        // Opening a FIFO without a writer would wait; with this it returns at once. A
        // terminal named here never becomes this process's controlling terminal.
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .and_then(|file| {
            if !file.metadata()?.is_file() {
                return Err(std::io::Error::other("it is not a regular file"));
            }
            file.take(64 * 1024 + 1).read_to_end(&mut bytes)
        })
        .map_err(|e| format!("reading the setup configuration {shown}: {e}"))?;
    let configured = Input::from_configuration(&bytes).map_err(|e| {
        // The rule alone: the error's own prefix speaks of choosing an instance.
        let why = match e {
            org_host::instance::Error::Invalid(why) => why.to_owned(),
            other => other.to_string(),
        };
        format!("{shown}: {why}; nothing was changed")
    })?;
    configured
        .input
        .fits(org_platform_host::credentials::protected_store().ok())
        .map_err(|why| format!("{shown}: {why}; nothing was changed"))?;
    Ok(Configuration(configured))
}

/// Whether a configuration is the one `record` froze: its input and its supplied pair.
pub(super) fn same_configuration(configured: &Configured, record: &Record) -> bool {
    configured.input == record.input && configured.tls == record.tls
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_bind_enforces_https_mandatory_auth_and_infers_origin() {
        let ip: IpAddr = "100.64.54.90".parse().unwrap();
        let rb = RemoteBind::parse_with_ip_probe("0.0.0.0:7420", None, None, None, |_| Some(ip))
            .unwrap();
        assert_eq!(rb.listen.address(), IpAddr::from([0, 0, 0, 0]));
        assert_eq!(rb.listen.port(), 7420);
        assert_eq!(rb.listen.origin().as_str(), "https://100.64.54.90:7420");
        assert!(!rb.listen.allows_local_authless());

        // Wildcard bind with no --origin and no detectable non-loopback IP must fail closed
        // instead of silently freezing https://localhost:7420.
        assert!(
            RemoteBind::parse_with_ip_probe("0.0.0.0:7420", None, None, None, |_| None).is_err()
        );

        // Relative `./` paths normalize cleanly without `.` components; `..` is rejected.
        let with_origin = RemoteBind::parse_with_ip_probe(
            "0.0.0.0:7420",
            Some("https://hq.tail.ts.net:7420"),
            Some(Path::new("./cert.pem")),
            Some(Path::new("./key.pem")),
            |_| None,
        )
        .unwrap();
        assert_eq!(
            with_origin.listen.origin().as_str(),
            "https://hq.tail.ts.net:7420"
        );
        let tls = with_origin.tls.as_ref().expect("supplied TLS");
        assert!(tls.cert.is_absolute());
        assert!(!tls.cert.to_string_lossy().contains("/./"));
        assert!(!with_origin.listen.allows_local_authless());

        assert!(RemoteBind::parse_with_ip_probe(
            "0.0.0.0:7420",
            Some("https://hq.tail.ts.net:7420"),
            Some(Path::new("../cert.pem")),
            Some(Path::new("./key.pem")),
            |_| None,
        )
        .is_err());

        // Plain http origin and unpaired TLS files must fail closed.
        assert!(RemoteBind::parse_with_ip_probe(
            "0.0.0.0:7420",
            Some("http://hq.tail.ts.net:7420"),
            None,
            None,
            |_| None
        )
        .is_err());
        assert!(RemoteBind::parse_with_ip_probe(
            "0.0.0.0:7420",
            None,
            Some(Path::new("/etc/hq/cert.pem")),
            None,
            |_| None
        )
        .is_err());
        assert!(RemoteBind::parse_with_ip_probe("0.0.0.0:0", None, None, None, |_| None).is_err());
    }
}
