//! An instance's browser listener as setup and the registered start both see it: whether the
//! listener saved for a start still matches the one setup froze, and what is said about a
//! plain-HTTP listener on a published port.

use org_host_control::listen::{ListenConfig, ListenMode};

/// What setup and the host say about the exposure of an explicit plain-HTTP listener.
pub fn published_http_notice(listen: &ListenConfig) -> String {
    format!(
        "serving plain HTTP on a published port ({}). Every machine that can reach the \
         listen address can reach sign-in and sessions in plain text. In Docker, publish \
         only on the host's 127.0.0.1 (docker run -p 127.0.0.1:{port}:{port}). Open {}. \
         For HTTPS, set up an instance with \"scheme\": \"https\".",
        std::net::SocketAddr::new(listen.address(), listen.port()),
        listen.origin().as_str(),
        port = listen.port(),
    )
}

/// Whether an instance's saved browser listener matches its frozen setup record: either
/// identical, an opt-in HTTPS upgrade / HSTS update (`ADR-0033`) preserving the exact
/// reserved listen address, port, origin host, and origin port, or a Tier-1 loopback HTTP to
/// Tier-2 Main HQ local domain (`https://agentic-org.internal` on `127.0.0.2:443`, `ADR-0046`)
/// transition. Downgrades from off-loopback `https` to plain HTTP and arbitrary off-loopback
/// host/port changes remain refused.
pub fn browser_matches_setup(active: &ListenConfig, setup: &ListenConfig) -> bool {
    if active == setup {
        return true;
    }
    if active.is_local_domain()
        && setup.allows_local_authless()
        && setup.scheme() != ListenMode::Https
    {
        return true;
    }
    active.scheme() == ListenMode::Https
        && active.address() == setup.address()
        && active.port() == setup.port()
        && active.origin().host() == setup.origin().host()
        && active.origin().port() == setup.origin().port()
}

#[cfg(test)]
mod tests {
    use super::*;
    use org_host_control::listen::Hsts;

    #[test]
    fn browser_matches_setup_allows_tier1_to_tier2_local_domain_and_refuses_off_loopback_mutations()
    {
        let tier1: ListenConfig = serde_json::from_str(
            r#"{"address":"127.0.0.1","port":7420,"scheme":"http_loopback","origin":"http://127.0.0.1:7420","hsts":"off"}"#,
        )
        .unwrap();
        let tier2 = ListenConfig::local_domain(Hsts::Off);
        let off_loopback: ListenConfig = serde_json::from_str(
            r#"{"address":"0.0.0.0","port":443,"scheme":"https","origin":"https://office.example","hsts":"off"}"#,
        )
        .unwrap();

        assert!(browser_matches_setup(&tier2, &tier1));
        assert!(browser_matches_setup(&tier1, &tier1));
        assert!(!browser_matches_setup(&off_loopback, &tier1));
        assert!(!browser_matches_setup(&tier2, &off_loopback));
        assert!(!browser_matches_setup(&tier1, &off_loopback));
    }
}
