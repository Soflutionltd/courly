//! The HTTP client for URLs a sender chose: remote images, sender logos,
//! unsubscribe links. Shared by the app and the Service so both reach the
//! web through the same guard.
//!
//! A sender chooses these URLs, so they must not reach the user's own
//! machine or network (router admin pages, LAN services, cloud metadata).
//! Names are checked after DNS resolution, which also covers rebinding.
//!
//! This client never goes through a proxy, the system's included. Through a
//! proxy the name is resolved by the proxy, not here, so the check above
//! would look at the proxy's address and let a name that points inside the
//! network through. On a network that only lets traffic out through a
//! proxy, remote content then stays unloaded rather than unchecked.

use std::net::{IpAddr, SocketAddr};
use std::sync::LazyLock;
use std::time::Duration;

use reqwest::Url;

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 5;

static HTTP: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent("Mozilla/5.0")
        .no_proxy()
        .dns_resolver(PublicOnlyResolver)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if is_public_url(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|e| log::warn!("public HTTP client unavailable: {e}"))
        .ok()
});

/// Resolves a name to its public addresses only, and fails when it has
/// none.
pub struct PublicOnlyResolver;

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let public: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|addr| is_public_ip(addr.ip()))
                .collect();
            if public.is_empty() {
                return Err(format!("{host} resolves to no public address").into());
            }
            let addrs: reqwest::dns::Addrs = Box::new(public.into_iter());
            Ok(addrs)
        })
    }
}

/// The HTTP client for URLs a sender chose: it never reaches the user's own
/// machine or network, whatever the name resolves to or redirects to.
pub fn public_http_client() -> Option<&'static reqwest::Client> {
    HTTP.as_ref()
}

/// IP literals never reach the resolver, so the URL host is checked too.
pub fn is_public_url(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    match host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    {
        Ok(ip) => is_public_ip(ip),
        Err(_) => {
            let name = host.trim_end_matches('.');
            !(name.eq_ignore_ascii_case("localhost")
                || name.to_ascii_lowercase().ends_with(".localhost"))
        }
    }
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_multicast()
                || ip.is_documentation()
                || a == 0
                || (a == 100 && (64..128).contains(&b))
                || a >= 240)
        }
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(mapped) => is_public_ip(IpAddr::V4(mapped)),
            None => {
                !(ip.is_unspecified()
                    || ip.is_loopback()
                    || ip.is_multicast()
                    || ip.is_unique_local()
                    || ip.is_unicast_link_local())
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_content_never_targets_local_or_private_hosts() {
        for blocked in [
            "http://127.0.0.1/x.png",
            "http://localhost/x.png",
            "http://router.localhost./x.png",
            "http://192.168.1.1/cgi-bin/reboot",
            "http://10.0.0.5/",
            "http://172.20.0.1/",
            "http://169.254.169.254/latest/meta-data",
            "http://100.64.0.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:192.168.1.1]/",
        ] {
            let url = Url::parse(blocked).expect("url");
            assert!(!is_public_url(&url), "{blocked}");
        }
        for allowed in [
            "https://images.example.com/logo.png",
            "http://93.184.216.34/pixel.gif",
            "https://[2606:4700::1111]/x.png",
        ] {
            let url = Url::parse(allowed).expect("url");
            assert!(is_public_url(&url), "{allowed}");
        }
    }

    #[tokio::test]
    async fn names_resolving_to_loopback_are_refused() {
        use reqwest::dns::Resolve;

        let name: reqwest::dns::Name = "localhost".parse().expect("name");
        assert!(PublicOnlyResolver.resolve(name).await.is_err());
    }
}
