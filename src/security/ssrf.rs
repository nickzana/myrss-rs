use reqwest::dns::{Addrs, Resolve, Resolving};
use std::{
    net::{IpAddr, ToSocketAddrs},
    sync::Arc,
};
use thiserror::Error;
use url::Url;

#[derive(Debug, Error)]
pub enum UrlGuardError {
    #[error("URL must be absolute")]
    NotAbsolute,
    #[error("only http and https feeds are supported")]
    Scheme,
    #[error("URL credentials are not allowed")]
    Credentials,
    #[error("feed port is not allowed")]
    Port,
    #[error("host cannot be resolved")]
    Resolve,
    #[error("destination is on a non-public network")]
    PrivateNetwork,
}

pub fn validate_url(
    raw: &str,
    allow_private: bool,
    allowed_hosts: &[String],
) -> Result<Url, UrlGuardError> {
    validate_url_inner(raw, allow_private, allowed_hosts, false)
}

/// Validate a feed URL when requests egress through an HTTP proxy.
///
/// With a proxy configured, feed hosts are resolved and fetched by the
/// proxy, not by this process. A local `to_socket_addrs` check would
/// (a) require external DNS reachability from this container — which does
/// not exist on `internal: true` docker networks — and (b) duplicate a
/// destination check the proxy's own network policy already enforces
/// (e.g. gluetun's firewall drops RFC1918 destinations). Every check that
/// does not require DNS is kept: scheme, credentials, port, and literal-IP
/// rejection. Only the live resolution step is skipped.
pub fn validate_url_proxy(
    raw: &str,
    allow_private: bool,
    allowed_hosts: &[String],
) -> Result<Url, UrlGuardError> {
    validate_url_inner(raw, allow_private, allowed_hosts, true)
}

fn validate_url_inner(
    raw: &str,
    allow_private: bool,
    allowed_hosts: &[String],
    skip_dns_check: bool,
) -> Result<Url, UrlGuardError> {
    let url = Url::parse(raw).map_err(|_| UrlGuardError::NotAbsolute)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(UrlGuardError::Scheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlGuardError::Credentials);
    }
    let port = url.port_or_known_default().ok_or(UrlGuardError::Port)?;
    let host = url.host_str().ok_or(UrlGuardError::Resolve)?;
    let explicitly_allowed = allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(host));
    if !(port == 80 || port == 443 || allow_private || explicitly_allowed) {
        return Err(UrlGuardError::Port);
    }
    if allow_private || explicitly_allowed {
        return Ok(url);
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        if !is_public_ip(ip) {
            return Err(UrlGuardError::PrivateNetwork);
        }
        return Ok(url);
    }
    if skip_dns_check {
        // Hostname destinations are resolved by the proxy; the local
        // resolver cannot (and need not) see them.
        return Ok(url);
    }
    let mut resolved = (host, port)
        .to_socket_addrs()
        .map_err(|_| UrlGuardError::Resolve)?;
    let mut found = false;
    for addr in &mut resolved {
        found = true;
        if !is_public_ip(addr.ip()) {
            return Err(UrlGuardError::PrivateNetwork);
        }
    }
    if !found {
        return Err(UrlGuardError::Resolve);
    }
    Ok(url)
}

pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.octets()[0] == 0
                || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1])))
        }
        IpAddr::V6(v6) => {
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local())
        }
    }
}

#[derive(Debug, Clone)]
pub struct PublicDnsResolver {
    allow_private: bool,
    allowed_hosts: Arc<[String]>,
}

impl PublicDnsResolver {
    pub fn new(allow_private: bool, allowed_hosts: Vec<String>) -> Self {
        Self {
            allow_private,
            allowed_hosts: allowed_hosts.into(),
        }
    }
}

impl Resolve for PublicDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> Resolving {
        let host = name.as_str().to_owned();
        let allow_private = self.allow_private;
        let explicitly_allowed = self
            .allowed_hosts
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&host));
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?
                .collect::<Vec<_>>();
            if addrs.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "host did not resolve",
                )
                .into());
            }
            if !allow_private
                && !explicitly_allowed
                && addrs.iter().any(|addr| !is_public_ip(addr.ip()))
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "destination is on a non-public network",
                )
                .into());
            }
            let out: Addrs = Box::new(addrs.into_iter());
            Ok(out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_local_and_non_http() {
        assert!(matches!(
            validate_url("http://127.0.0.1/feed", false, &[]),
            Err(UrlGuardError::PrivateNetwork)
        ));
        assert!(matches!(
            validate_url("file:///tmp/feed", false, &[]),
            Err(UrlGuardError::Scheme)
        ));
        assert!(validate_url("http://example.com:8080/feed", false, &[]).is_err());
    }
    #[test]
    fn proxy_mode_keeps_non_dns_checks() {
        // Literal private IPs are still rejected without any DNS lookup.
        assert!(matches!(
            validate_url_proxy("http://127.0.0.1/feed", false, &[]),
            Err(UrlGuardError::PrivateNetwork)
        ));
        assert!(matches!(
            validate_url_proxy("http://192.168.0.1/feed", false, &[]),
            Err(UrlGuardError::PrivateNetwork)
        ));
        for url in ["http://[::1]/", "http://[::ffff:127.0.0.1]/"] {
            assert!(matches!(
                validate_url_proxy(url, false, &[]),
                Err(UrlGuardError::PrivateNetwork)
            ));
        }
        // Scheme, credentials and port checks still apply.
        assert!(matches!(
            validate_url_proxy("file:///tmp/feed", false, &[]),
            Err(UrlGuardError::Scheme)
        ));
        assert!(validate_url_proxy("http://user:pass@example.com/feed", false, &[]).is_err());
        assert!(validate_url_proxy("http://example.com:8080/feed", false, &[]).is_err());
        // A hostname that cannot be resolved locally is accepted in proxy
        // mode: resolution is the proxy's job. This is what allows the
        // container to run on an `internal: true` docker network.
        assert!(
            validate_url_proxy("https://nonexistent-host-for-test.invalid/feed", false, &[])
                .is_ok()
        );
    }
}
