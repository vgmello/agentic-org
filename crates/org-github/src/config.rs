//! SSRF-hardened GitHub URL/IP validation and repository slug validation.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::error::GitHubError;

/// Strictly validated GitHub repository `owner/repo` slug (zero traversal or control characters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedRepoSlug {
    owner: String,
    repo: String,
}

impl ValidatedRepoSlug {
    pub fn new(owner: &str, repo: &str) -> Result<Self, GitHubError> {
        if owner.chars().any(char::is_control) || repo.chars().any(char::is_control) {
            return Err(GitHubError::InvalidConfig(
                "repository slug must not contain control characters".into(),
            ));
        }
        let owner = owner.trim();
        let repo = repo.trim();
        validate_owner_segment(owner)?;
        validate_repo_segment(repo)?;
        Ok(Self {
            owner: owner.to_owned(),
            repo: repo.to_owned(),
        })
    }

    /// Parses `"owner/repo"` into a validated slug.
    pub fn parse_full_name(full_name: &str) -> Result<Self, GitHubError> {
        if full_name.chars().any(char::is_control) {
            return Err(GitHubError::InvalidConfig(
                "repository slug must not contain control characters".into(),
            ));
        }
        let trimmed = full_name.trim();
        let (owner, repo) = trimmed.split_once('/').ok_or_else(|| {
            GitHubError::InvalidConfig("repository slug must have the form `owner/repo`".into())
        })?;
        if repo.contains('/') {
            return Err(GitHubError::InvalidConfig(
                "repository slug must contain exactly one `/`".into(),
            ));
        }
        Self::new(owner, repo)
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// Case-insensitive GitHub `owner/repo` equality.
    pub fn matches_full_name(&self, other: &str) -> bool {
        self.full_name().eq_ignore_ascii_case(other.trim())
    }
}

/// Validates a GitHub-originated HTML/diff/details URL: strictly `https://`, no userinfo, no
/// control chars, bounded length. Returns `None` for any disallowed scheme (`javascript:`, `http:`).
pub fn validate_html_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || !is_safe_url_chars(trimmed) {
        return None;
    }
    let rest = trimmed.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, _) = split_strict_authority(authority).ok()?;
    let lower = host.to_ascii_lowercase();
    validate_public_host(&lower).ok()?;
    Some(trimmed.to_owned())
}

fn validate_owner_segment(owner: &str) -> Result<(), GitHubError> {
    let valid = !owner.is_empty()
        && owner.len() <= 39
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && !owner.contains("--")
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !valid {
        return Err(GitHubError::InvalidConfig(
            "GitHub owner must be 1..=39 ASCII alphanumerics or single hyphens".into(),
        ));
    }
    Ok(())
}

fn validate_repo_segment(repo: &str) -> Result<(), GitHubError> {
    let valid = !repo.is_empty()
        && repo.len() <= 100
        && repo != "."
        && repo != ".."
        && !repo.contains("..")
        && !repo.starts_with('.')
        && !repo.ends_with('.')
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !valid {
        return Err(GitHubError::InvalidConfig(
            "GitHub repo must be 1..=100 safe ASCII characters with no traversal".into(),
        ));
    }
    Ok(())
}

fn validate_public_host(host_lower: &str) -> Result<(), GitHubError> {
    if host_lower.is_empty() || host_lower.starts_with('.') || host_lower.ends_with('.') {
        return Err(GitHubError::InvalidEndpoint(
            "GitHub API host must be canonical without leading or trailing dots".into(),
        ));
    }
    if host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
        || host_lower.ends_with(".internal")
    {
        return Err(GitHubError::InvalidEndpoint(
            "GitHub API base URL cannot target localhost or internal hostnames".into(),
        ));
    }
    if let Ok(ip) = host_lower.parse::<IpAddr>() {
        if is_disallowed_ip(ip) {
            return Err(GitHubError::InvalidEndpoint(
                "GitHub API base URL cannot target loopback, private, or link-local addresses"
                    .into(),
            ));
        }
    } else if looks_like_noncanonical_ip_literal(host_lower) {
        return Err(GitHubError::InvalidEndpoint(
            "GitHub API base URL cannot use non-canonical numeric IP literals".into(),
        ));
    }
    Ok(())
}

fn split_strict_authority(authority: &str) -> Result<(&str, u16), GitHubError> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest
            .find(']')
            .ok_or_else(|| GitHubError::InvalidEndpoint("malformed bracketed IPv6 host".into()))?;
        let host = &rest[..end];
        let port = parse_optional_port(&rest[end + 1..])?;
        if host.is_empty() || host.contains('%') || host.parse::<Ipv6Addr>().is_err() {
            return Err(GitHubError::InvalidEndpoint(
                "invalid IPv6 host literal".into(),
            ));
        }
        return Ok((host, port));
    }
    if authority.contains('[') || authority.contains(']') {
        return Err(GitHubError::InvalidEndpoint(
            "malformed authority brackets".into(),
        ));
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, parse_port_digits(p)?),
        None => (authority, 443),
    };
    if host.is_empty()
        || host
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || b == b'-' || b == b'.'))
    {
        return Err(GitHubError::InvalidEndpoint(
            "GitHub API host contains invalid characters".into(),
        ));
    }
    Ok((host, port))
}

fn parse_optional_port(after: &str) -> Result<u16, GitHubError> {
    if after.is_empty() {
        return Ok(443);
    }
    let digits = after.strip_prefix(':').ok_or_else(|| {
        GitHubError::InvalidEndpoint("unexpected trailing characters after host".into())
    })?;
    parse_port_digits(digits)
}

fn parse_port_digits(digits: &str) -> Result<u16, GitHubError> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(GitHubError::InvalidEndpoint(
            "invalid port in GitHub API URL".into(),
        ));
    }
    let port: u16 = digits
        .parse()
        .map_err(|_| GitHubError::InvalidEndpoint("port out of range in GitHub API URL".into()))?;
    if port == 0 {
        return Err(GitHubError::InvalidEndpoint(
            "port 0 is invalid in GitHub API URL".into(),
        ));
    }
    Ok(port)
}

fn looks_like_noncanonical_ip_literal(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
        return true;
    }
    parts.iter().all(|part| {
        if let Some(hex) = part.strip_prefix("0x") {
            !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())
        } else {
            part.bytes().all(|b| b.is_ascii_digit())
        }
    })
}

/// Returns `true` when `ip` is loopback, RFC1918 private, link-local, CGNAT, ULA, unspecified,
/// multicast, broadcast, or documentation/special-use (SSRF blocklist).
pub fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_v4(v4),
        IpAddr::V6(v6) => is_disallowed_v6(v6),
    }
}

fn is_disallowed_v4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    let special = matches!(
        (a, b, c),
        (0, _, _)
            | (100, 64..=127, _)
            | (192, 0, 0)
            | (192, 0, 2)
            | (198, 18..=19, _)
            | (198, 51, 100)
            | (203, 0, 113)
            | (240..=255, _, _)
    );
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_multicast()
        || v4.is_broadcast()
        || special
}

fn is_disallowed_v6(v6: Ipv6Addr) -> bool {
    let segs = v6.segments();
    v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || is_disallowed_v6_prefix(segs)
        || is_disallowed_v6_embedded_v4(v6, segs)
}

fn is_disallowed_v6_prefix(segs: [u16; 8]) -> bool {
    let unique_local = (segs[0] & 0xfe00) == 0xfc00;
    let link_local = (segs[0] & 0xffc0) == 0xfe80;
    let deprecated_site_local = (segs[0] & 0xffc0) == 0xfec0;
    let nat64 = segs[0..6] == [0x0064, 0xff9b, 0, 0, 0, 0] || segs[0..3] == [0x0064, 0xff9b, 1];
    let discard = segs[0..4] == [0x0100, 0, 0, 0];
    let ipv4_translated = segs[0..6] == [0, 0, 0, 0, 0xffff, 0];
    let six_to_four = segs[0] == 0x2002;
    let teredo = segs[0] == 0x2001 && segs[1] == 0x0000;
    let documentation = segs[0] == 0x2001 && segs[1] == 0x0db8;
    unique_local
        || link_local
        || deprecated_site_local
        || nat64
        || discard
        || ipv4_translated
        || six_to_four
        || teredo
        || documentation
}

fn is_disallowed_v6_embedded_v4(v6: Ipv6Addr, segs: [u16; 8]) -> bool {
    if v6.to_ipv4_mapped().is_some_and(is_disallowed_v4) {
        return true;
    }
    let ipv4_compat = segs[0..6] == [0; 6] && (segs[6] != 0 || segs[7] > 1);
    if !ipv4_compat {
        return false;
    }
    let b6 = segs[6].to_be_bytes();
    let b7 = segs[7].to_be_bytes();
    is_disallowed_v4(Ipv4Addr::new(b6[0], b6[1], b7[0], b7[1]))
}

pub(crate) fn is_safe_url_chars(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| (0x21..=0x7e).contains(&b) && b != b'"' && b != b'\\')
}
