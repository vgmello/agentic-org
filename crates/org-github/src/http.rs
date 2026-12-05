//! Consumer-owned [`GitHubHttpClient`] port and SSRF-hardened production HTTPS adapter.
//!
//! Endpoints are fixed to `https://api.github.com` (bearer auth required) and
//! `https://github.com/login/...` (no auth, `Accept: application/json`), constructible only inside
//! `org-github`. The production adapter (`SystemGitHubHttpClient`) invokes `/usr/bin/curl` with
//! `--disable` first, cleared child environment, proxies disabled (`--noproxy *`), redirects
//! disabled (`--no-location`), DNS resolved and validated against the SSRF IP blocklist before
//! pinning via `--resolve`, credentials passed strictly over stdin (`--config -`) in a zeroizing
//! buffer, finite deadlines, and strict `<= 2 MiB` bounded stdout reading into a zeroizing buffer.

use std::fmt;
use std::io::{Read, Write};
use std::net::{IpAddr, ToSocketAddrs};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::config::{is_disallowed_ip, is_safe_url_chars};
use crate::error::GitHubError;

/// Strict maximum HTTP response body size accepted from GitHub APIs (2 MiB).
pub const MAX_GITHUB_HTTP_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// Default finite timeout for one GitHub API request.
pub const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(10);

const GITHUB_API_HOST: &str = "api.github.com";
const GITHUB_LOGIN_HOST: &str = "github.com";
const HTTPS_PORT: u16 = 443;
const MAX_URL_BYTES: usize = 2048;
const MAX_DNS_TIMEOUT: Duration = Duration::from_millis(1_500);
const MAX_CONCURRENT_DNS_LOOKUPS: usize = 16;

static ACTIVE_DNS_LOOKUPS: AtomicUsize = AtomicUsize::new(0);

struct DnsPermit;

impl DnsPermit {
    fn try_acquire() -> Option<Self> {
        let mut cur = ACTIVE_DNS_LOOKUPS.load(Ordering::Acquire);
        loop {
            if cur >= MAX_CONCURRENT_DNS_LOOKUPS {
                return None;
            }
            match ACTIVE_DNS_LOOKUPS.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self),
                Err(next) => cur = next,
            }
        }
    }
}

impl Drop for DnsPermit {
    fn drop(&mut self) {
        ACTIVE_DNS_LOOKUPS.fetch_sub(1, Ordering::Release);
    }
}

/// HTTP verb supported by [`GitHubHttpClient`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
}

impl HttpMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// Fixed GitHub login endpoints used for OAuth device flow (no Authorization header allowed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoginEndpoint {
    DeviceCode,
    AccessToken,
}

impl LoginEndpoint {
    fn path(self) -> &'static str {
        match self {
            Self::DeviceCode => "/login/device/code",
            Self::AccessToken => "/login/oauth/access_token",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum EndpointInner {
    Api(String),
    Login(LoginEndpoint),
}

/// Fixed GitHub HTTPS endpoint, constructible only inside `org-github`.
///
/// `Debug` prints `https://<host><path>` without any query string.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint(EndpointInner);

impl Endpoint {
    pub(crate) fn api(path: impl Into<String>) -> Result<Self, GitHubError> {
        let path = path.into();
        if !path.starts_with('/')
            || path.len() > MAX_URL_BYTES - 32
            || !is_safe_url_chars(&path)
            || path.contains('#')
        {
            return Err(GitHubError::InvalidEndpoint(
                "GitHub API endpoint path is malformed".into(),
            ));
        }
        let path_part = path.split('?').next().unwrap_or("");
        if path_part.contains("..") || path_part.contains("//") {
            return Err(GitHubError::InvalidEndpoint(
                "GitHub API endpoint path cannot contain traversal segments".into(),
            ));
        }
        Ok(Self(EndpointInner::Api(path)))
    }

    pub(crate) fn login(kind: LoginEndpoint) -> Self {
        Self(EndpointInner::Login(kind))
    }

    /// Fixed HTTPS host name (`api.github.com` or `github.com`).
    pub fn host(&self) -> &'static str {
        match &self.0 {
            EndpointInner::Api(_) => GITHUB_API_HOST,
            EndpointInner::Login(_) => GITHUB_LOGIN_HOST,
        }
    }

    /// Path component without any query string (safe for `Debug` and logging).
    pub fn path_without_query(&self) -> &str {
        match &self.0 {
            EndpointInner::Api(path) => path.split('?').next().unwrap_or(path),
            EndpointInner::Login(kind) => kind.path(),
        }
    }

    pub(crate) fn full_url(&self) -> String {
        match &self.0 {
            EndpointInner::Api(path) => format!("https://{GITHUB_API_HOST}{path}"),
            EndpointInner::Login(kind) => format!("https://{GITHUB_LOGIN_HOST}{}", kind.path()),
        }
    }

    fn is_api(&self) -> bool {
        matches!(self.0, EndpointInner::Api(_))
    }
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "https://{}{}", self.host(), self.path_without_query())
    }
}

/// Authentication attached to an outbound [`GitHubHttpRequest`].
#[derive(Clone)]
pub(crate) enum HttpAuth {
    None,
    Bearer(Zeroizing<String>),
}

impl fmt::Debug for HttpAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Bearer(_) => f.write_str("Bearer(<redacted>)"),
        }
    }
}

/// `Accept` header profile for an outbound [`GitHubHttpRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceptHeader {
    /// `application/vnd.github+json` plus `X-GitHub-Api-Version: 2022-11-28`.
    GitHubJson,
    /// `application/json` (used for `/login/*` device flow endpoints).
    Json,
}

/// Outbound GitHub HTTPS request.
///
/// Constructible only inside `org-github`. Bearer tokens and request bodies are zeroized on drop,
/// and `Debug` prints only `host + path` (never query strings, tokens, or bodies).
#[derive(Clone)]
pub struct GitHubHttpRequest {
    pub(crate) method: HttpMethod,
    pub(crate) endpoint: Endpoint,
    pub(crate) auth: HttpAuth,
    pub(crate) accept: AcceptHeader,
    pub(crate) json_body: Option<Zeroizing<String>>,
    pub(crate) timeout: Duration,
}

impl GitHubHttpRequest {
    pub(crate) fn api(
        method: HttpMethod,
        path: impl Into<String>,
        bearer_token: Zeroizing<String>,
        json_body: Option<Zeroizing<String>>,
        timeout: Duration,
    ) -> Result<Self, GitHubError> {
        let req = Self {
            method,
            endpoint: Endpoint::api(path)?,
            auth: HttpAuth::Bearer(bearer_token),
            accept: AcceptHeader::GitHubJson,
            json_body,
            timeout,
        };
        validate_request(&req)?;
        Ok(req)
    }

    pub(crate) fn login(
        endpoint: LoginEndpoint,
        json_body: Zeroizing<String>,
        timeout: Duration,
    ) -> Result<Self, GitHubError> {
        let req = Self {
            method: HttpMethod::Post,
            endpoint: Endpoint::login(endpoint),
            auth: HttpAuth::None,
            accept: AcceptHeader::Json,
            json_body: Some(json_body),
            timeout,
        };
        validate_request(&req)?;
        Ok(req)
    }

    pub fn method(&self) -> HttpMethod {
        self.method
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn accept(&self) -> AcceptHeader {
        self.accept
    }

    pub fn has_auth(&self) -> bool {
        matches!(self.auth, HttpAuth::Bearer(_))
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }
}

impl fmt::Debug for GitHubHttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHubHttpRequest")
            .field("method", &self.method)
            .field("endpoint", &self.endpoint)
            .field("auth", &self.auth)
            .field("accept", &self.accept)
            .field("has_body", &self.json_body.is_some())
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Bounded HTTP response returned by [`GitHubHttpClient`]. Body bytes are zeroized on drop and
/// never printed in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct GitHubHttpResponse {
    pub status: u16,
    pub body: Zeroizing<Vec<u8>>,
}

impl GitHubHttpResponse {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: Zeroizing::new(body.into()),
        }
    }
}

impl fmt::Debug for GitHubHttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHubHttpResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// Consumer-owned HTTPS transport port for GitHub calls.
pub trait GitHubHttpClient: Send + Sync {
    fn send(&self, req: &GitHubHttpRequest) -> Result<GitHubHttpResponse, GitHubError>;
}

/// Production SSRF-hardened GitHub HTTPS client invoking `/usr/bin/curl`.
#[derive(Debug, Default)]
pub struct SystemGitHubHttpClient;

impl GitHubHttpClient for SystemGitHubHttpClient {
    fn send(&self, req: &GitHubHttpRequest) -> Result<GitHubHttpResponse, GitHubError> {
        validate_request(req)?;
        let host = req.endpoint.host();
        let deadline = Instant::now()
            + req
                .timeout
                .clamp(Duration::from_millis(200), Duration::from_secs(30));
        let pinned_ip = resolve_and_validate_ip(host, HTTPS_PORT, deadline)?;
        let rem = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(GitHubError::Timeout)?;
        let max_secs = format!("{:.3}", rem.as_secs_f64().clamp(0.1, 30.0));
        let connect_secs = format!("{:.3}", rem.as_secs_f64().clamp(0.1, 5.0));
        let config_body = build_curl_stdin_config(req, host, pinned_ip)?;

        let mut child = Command::new("/usr/bin/curl")
            .env_clear()
            .args([
                "--disable",
                "--silent",
                "--show-error",
                "--globoff",
                "--noproxy",
                "*",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--no-location",
                "--connect-timeout",
                &connect_secs,
                "--max-time",
                &max_secs,
                "--max-filesize",
                &MAX_GITHUB_HTTP_RESPONSE_BYTES.to_string(),
                "--write-out",
                "\n%{http_code}",
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| {
                GitHubError::Transport("HTTPS transport executable is unavailable".into())
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            if Instant::now() >= deadline {
                drop(stdin);
                kill_and_reap(&mut child);
                return Err(GitHubError::Timeout);
            }
            if stdin.write_all(config_body.as_bytes()).is_err() {
                drop(stdin);
                kill_and_reap(&mut child);
                return Err(GitHubError::Transport(
                    "failed writing GitHub HTTPS request".into(),
                ));
            }
        }

        let raw_stdout = read_bounded_stdout(&mut child)?;
        let status = child.wait().map_err(|_| {
            GitHubError::Transport("failed waiting for GitHub HTTPS request".into())
        })?;
        if Instant::now() >= deadline {
            return Err(GitHubError::Timeout);
        }
        if !status.success() {
            return Err(GitHubError::Transport(
                "GitHub API request failed or timed out".into(),
            ));
        }
        parse_curl_output(&raw_stdout)
    }
}

pub(crate) fn validate_request(req: &GitHubHttpRequest) -> Result<(), GitHubError> {
    let url = req.endpoint.full_url();
    if url.len() > MAX_URL_BYTES || !is_safe_url_chars(&url) || url.contains('#') {
        return Err(GitHubError::InvalidEndpoint(
            "GitHub request URL is too long or contains disallowed characters".into(),
        ));
    }
    match (&req.endpoint.is_api(), &req.auth) {
        (true, HttpAuth::Bearer(tok)) => validate_bearer_token(tok.as_str())?,
        (true, HttpAuth::None) => {
            return Err(GitHubError::InvalidConfig(
                "GitHub API requests require a bearer token".into(),
            ));
        }
        (false, HttpAuth::Bearer(_)) => {
            return Err(GitHubError::InvalidConfig(
                "bearer token is not allowed on non-API GitHub endpoints".into(),
            ));
        }
        (false, HttpAuth::None) => {
            if req.accept != AcceptHeader::Json {
                return Err(GitHubError::InvalidConfig(
                    "GitHub login endpoints require Accept: application/json".into(),
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_bearer_token(token: &str) -> Result<(), GitHubError> {
    if token.is_empty()
        || token.len() > 8192
        || !token
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
    {
        return Err(GitHubError::InvalidConfig(
            "bearer token contains disallowed header characters".into(),
        ));
    }
    Ok(())
}

fn resolve_and_validate_ip(
    host: &str,
    port: u16,
    deadline: Instant,
) -> Result<IpAddr, GitHubError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_disallowed_ip(ip) {
            return Err(GitHubError::InvalidEndpoint(
                "GitHub API host cannot target private or loopback IP".into(),
            ));
        }
        return Ok(ip);
    }
    let rem = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or(GitHubError::Timeout)?;
    let permit = DnsPermit::try_acquire()
        .ok_or_else(|| GitHubError::Transport("DNS resolver concurrency limit reached".into()))?;
    let host_owned = host.to_owned();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _permit = permit;
        let res = (host_owned.as_str(), port)
            .to_socket_addrs()
            .map(|iter| iter.map(|sa| sa.ip()).collect::<Vec<_>>());
        let _ = tx.send(res);
    });
    let addrs = rx
        .recv_timeout(rem.min(MAX_DNS_TIMEOUT))
        .map_err(|_| {
            if Instant::now() >= deadline {
                GitHubError::Timeout
            } else {
                GitHubError::Transport("DNS lookup timed out".into())
            }
        })?
        .map_err(|_| GitHubError::Transport("could not resolve GitHub API host".into()))?;
    if addrs.is_empty() {
        return Err(GitHubError::Transport(
            "GitHub API host resolved to no addresses".into(),
        ));
    }
    if addrs.iter().any(|ip| is_disallowed_ip(*ip)) {
        return Err(GitHubError::InvalidEndpoint(
            "GitHub API host resolved to a disallowed private or loopback IP".into(),
        ));
    }
    Ok(addrs[0])
}

fn escape_curl_value(raw: &str) -> Result<Zeroizing<String>, GitHubError> {
    if raw.chars().any(char::is_control) {
        return Err(GitHubError::InvalidConfig(
            "request payload contains control characters".into(),
        ));
    }
    let mut out = Zeroizing::new(String::with_capacity(
        raw.len().saturating_mul(2).saturating_add(8),
    ));
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    Ok(out)
}

pub(crate) fn build_curl_stdin_config(
    req: &GitHubHttpRequest,
    host: &str,
    pinned_ip: IpAddr,
) -> Result<Zeroizing<String>, GitHubError> {
    validate_request(req)?;
    let url = req.endpoint.full_url();
    let token_len = match &req.auth {
        HttpAuth::Bearer(token) => token.len(),
        HttpAuth::None => 0,
    };
    let body_len = req.json_body.as_deref().map_or(0, String::len);
    let mut cfg = Zeroizing::new(String::with_capacity(
        512usize
            .saturating_add(url.len())
            .saturating_add(token_len)
            .saturating_add(body_len.saturating_mul(2)),
    ));
    cfg.push_str("request = \"");
    cfg.push_str(req.method.as_str());
    cfg.push_str("\"\nurl = \"");
    cfg.push_str(&url);
    cfg.push_str("\"\n");
    if host.parse::<IpAddr>().is_err() {
        let ip_str = match pinned_ip {
            IpAddr::V4(v4) => v4.to_string(),
            IpAddr::V6(v6) => format!("[{v6}]"),
        };
        cfg.push_str(&format!("resolve = \"{host}:{HTTPS_PORT}:{ip_str}\"\n"));
    }
    if let HttpAuth::Bearer(token) = &req.auth {
        cfg.push_str("header = \"Authorization: Bearer ");
        cfg.push_str(token.as_str());
        cfg.push_str("\"\n");
    }
    match req.accept {
        AcceptHeader::GitHubJson => {
            cfg.push_str("header = \"Accept: application/vnd.github+json\"\n");
            cfg.push_str("header = \"X-GitHub-Api-Version: 2022-11-28\"\n");
        }
        AcceptHeader::Json => {
            cfg.push_str("header = \"Accept: application/json\"\n");
        }
    }
    cfg.push_str("header = \"User-Agent: agentic-org-github/1\"\n");
    if let Some(body) = req.json_body.as_deref() {
        let escaped = escape_curl_value(body)?;
        cfg.push_str("header = \"Content-Type: application/json\"\n");
        cfg.push_str("data-raw = \"");
        cfg.push_str(escaped.as_str());
        cfg.push_str("\"\n");
    }
    Ok(cfg)
}

fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn read_bounded_stdout(child: &mut Child) -> Result<Zeroizing<Vec<u8>>, GitHubError> {
    let Some(stdout) = child.stdout.take() else {
        kill_and_reap(child);
        return Err(GitHubError::Transport(
            "transport stdout unavailable".into(),
        ));
    };
    let cap = MAX_GITHUB_HTTP_RESPONSE_BYTES + 64;
    // Token-bearing responses are small; starting at 4 KiB keeps them from reallocating, which
    // would free an unzeroized copy.
    let mut buf = Zeroizing::new(Vec::with_capacity(4096));
    if stdout.take((cap + 1) as u64).read_to_end(&mut buf).is_err() {
        kill_and_reap(child);
        return Err(GitHubError::Transport(
            "failed reading GitHub API response".into(),
        ));
    }
    if buf.len() > cap {
        kill_and_reap(child);
        return Err(GitHubError::Transport(
            "GitHub API response exceeded maximum 2 MiB size limit".into(),
        ));
    }
    Ok(buf)
}

pub(crate) fn parse_curl_output(raw: &[u8]) -> Result<GitHubHttpResponse, GitHubError> {
    let split = raw
        .iter()
        .rposition(|&b| b == b'\n')
        .ok_or_else(|| GitHubError::Transport("malformed HTTPS transport response".into()))?;
    let status_str = std::str::from_utf8(&raw[split + 1..])
        .map_err(|_| GitHubError::Transport("invalid HTTP status from transport".into()))?;
    let status: u16 = status_str
        .trim()
        .parse()
        .map_err(|_| GitHubError::Transport("unparseable HTTP status from transport".into()))?;
    let body_slice = &raw[..split];
    if body_slice.len() > MAX_GITHUB_HTTP_RESPONSE_BYTES {
        return Err(GitHubError::Transport(
            "GitHub API response exceeded maximum 2 MiB size limit".into(),
        ));
    }
    Ok(GitHubHttpResponse {
        status,
        body: Zeroizing::new(body_slice.to_vec()),
    })
}
