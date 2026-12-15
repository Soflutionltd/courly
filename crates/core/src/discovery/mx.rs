use crate::discovery::autoconfig;
use crate::discovery::registry;
use crate::discovery::types::{DiscoverySource, Protocol, ProtocolOption};
use hickory_resolver::TokioResolver;
use std::time::Duration;

/// Bound the DNS-only step before the other discovery stages can start.
const DNS_TIMEOUT: Duration = Duration::from_secs(3);
const MX_TIMEOUT: Duration = Duration::from_secs(5);

/// Standalone MX discovery. The full cascade reuses the same DNS answer.
pub async fn lookup(domain: &str, email: &str) -> (Vec<ProtocolOption>, Option<String>) {
    let hosts = exchanges(domain).await;
    if let Some((options, provider)) = direct_provider(&hosts) {
        return (options, Some(provider));
    }
    fallback(domain, email, &hosts).await
}

pub(super) async fn exchanges(domain: &str) -> Vec<String> {
    match tokio::time::timeout(DNS_TIMEOUT, query_exchanges(domain)).await {
        Ok(hosts) => hosts,
        Err(_) => {
            log::debug!("MX DNS lookup timed out for {domain}");
            Vec::new()
        }
    }
}

pub(super) async fn fallback(
    domain: &str,
    email: &str,
    hosts: &[String],
) -> (Vec<ProtocolOption>, Option<String>) {
    match tokio::time::timeout(MX_TIMEOUT, lookup_inner(domain, email, hosts)).await {
        Ok(result) => result,
        Err(_) => {
            log::debug!("MX lookup for {domain} timed out after 5s");
            (Vec::new(), None)
        }
    }
}

async fn query_exchanges(domain: &str) -> Vec<String> {
    let resolver =
        match TokioResolver::builder_tokio().and_then(hickory_resolver::ResolverBuilder::build) {
            Ok(r) => r,
            Err(e) => {
                log::debug!("MX resolver creation failed: {e}");
                return Vec::new();
            }
        };

    let mx_records = match resolver.mx_lookup(domain).await {
        Ok(records) => records,
        Err(e) => {
            log::debug!("MX lookup for {domain} failed: {e}");
            return Vec::new();
        }
    };

    // Sort by preference (lower = higher priority)
    let records = mx_records
        .answers()
        .iter()
        .filter_map(|rec| {
            if let hickory_resolver::proto::rr::RData::MX(mx) = &rec.data {
                Some((mx.preference, mx.exchange.to_utf8()))
            } else {
                None
            }
        })
        .collect();
    ordered_hosts(records)
}

fn ordered_hosts(mut records: Vec<(u16, String)>) -> Vec<String> {
    records.sort_unstable();
    let mut hosts = Vec::new();
    for (_, host) in records {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

fn provider_domain(host: &str) -> Option<&'static str> {
    if is_microsoft_365_mx(host) {
        return Some("outlook.com");
    }
    match host {
        "smtp.google.com"
        | "aspmx.l.google.com"
        | "alt1.aspmx.l.google.com"
        | "alt2.aspmx.l.google.com"
        | "alt3.aspmx.l.google.com"
        | "alt4.aspmx.l.google.com"
        | "aspmx2.googlemail.com"
        | "aspmx3.googlemail.com"
        | "aspmx4.googlemail.com"
        | "aspmx5.googlemail.com" => Some("gmail.com"),
        _ => None,
    }
}

/// Every advertised exchange must agree. DNS only selects a built-in
/// configuration; it never supplies an OAuth endpoint or client ID.
pub(super) fn direct_provider(hosts: &[String]) -> Option<(Vec<ProtocolOption>, String)> {
    let (first, rest) = hosts.split_first()?;
    let provider = provider_domain(first)?;
    if !rest
        .iter()
        .all(|host| provider_domain(host) == Some(provider))
    {
        return None;
    }
    try_registry_match(first)
}

async fn lookup_inner(
    domain: &str,
    email: &str,
    hosts: &[String],
) -> (Vec<ProtocolOption>, Option<String>) {
    for mx_host in hosts {
        // A single provider in a mixed set must not win by suffix or ordering.
        if mx_host.is_empty() || provider_domain(mx_host).is_some() {
            continue;
        }
        // Progressive suffix stripping: try each suffix against the registry
        if let Some((options, provider)) = try_registry_match(mx_host) {
            return (options, Some(provider));
        }

        // Try autoconfig on the MX base domain (eTLD+1 approximation)
        if let Some(base) = extract_base_domain(mx_host)
            && base != domain
        {
            let results = autoconfig::fetch(&base, email).await;
            if !results.is_empty() {
                let retagged = retag_results(results, mx_host);
                return (retagged, Some(base));
            }
        }
    }

    (Vec::new(), None)
}

fn try_registry_match(mx_host: &str) -> Option<(Vec<ProtocolOption>, String)> {
    if let Some(provider) = provider_domain(mx_host) {
        // Consumer IMAP would reject Microsoft work and school accounts.
        let mut options = registry::lookup(provider);
        options.retain(|option| {
            matches!(
                option.protocol,
                Protocol::MicrosoftGraph | Protocol::GmailApi
            )
        });
        return (!options.is_empty())
            .then(|| (retag_results(options, mx_host), provider.to_owned()));
    }
    let segments: Vec<&str> = mx_host.split('.').collect();
    for start in 0..segments.len().saturating_sub(1) {
        let candidate = segments[start..].join(".");
        let mut results = registry::lookup(&candidate);
        // A generic suffix is not proof of a hosted Google or Microsoft mailbox.
        results.retain(|option| {
            !matches!(
                option.protocol,
                Protocol::GmailApi | Protocol::MicrosoftGraph
            )
        });
        if !results.is_empty() {
            let retagged = retag_results(results, mx_host);
            return Some((retagged, candidate));
        }
    }
    None
}

/// Exchange Online uses both legacy targets and DNSSEC-enabled targets.
fn is_microsoft_365_mx(mx_host: &str) -> bool {
    [
        ".mail.protection.outlook.com",
        ".mail.eo.outlook.com",
        ".mx.microsoft",
    ]
    .iter()
    .any(|suffix| mx_host.len() > suffix.len() && mx_host.ends_with(suffix))
}

fn retag_results(results: Vec<ProtocolOption>, mx_host: &str) -> Vec<ProtocolOption> {
    results
        .into_iter()
        .map(|mut opt| {
            opt.source = DiscoverySource::MxLookup {
                mx_domain: mx_host.to_string(),
            };
            opt
        })
        .collect()
}

/// Simple base domain extraction: take last 2 segments, with exceptions
/// for known multi-part TLDs.
fn extract_base_domain(hostname: &str) -> Option<String> {
    let segments: Vec<&str> = hostname.split('.').collect();
    if segments.len() < 2 {
        return None;
    }

    // Known multi-part TLDs where we need 3 segments
    let multi_part_tlds = [
        "co.uk", "co.jp", "com.au", "com.br", "co.in", "co.nz", "co.za", "com.mx", "com.ar",
        "com.sg",
    ];

    let last_two = format!(
        "{}.{}",
        segments[segments.len() - 2],
        segments[segments.len() - 1]
    );

    if multi_part_tlds.contains(&last_two.as_str()) && segments.len() >= 3 {
        Some(format!("{}.{last_two}", segments[segments.len() - 3],))
    } else {
        Some(last_two)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protocols(mx_host: &str) -> Vec<Protocol> {
        try_registry_match(mx_host)
            .expect("registry match")
            .0
            .into_iter()
            .map(|opt| opt.protocol)
            .collect()
    }

    #[test]
    fn microsoft_365_mx_offers_only_graph() {
        let found = protocols("example-fr.mail.protection.outlook.com");
        assert_eq!(found.len(), 1);
        assert!(matches!(found[0], Protocol::MicrosoftGraph));
    }

    #[test]
    fn consumer_outlook_mx_keeps_imap() {
        let found = protocols("outlook-com.olc.protection.outlook.com");
        assert!(found.iter().any(|p| matches!(p, Protocol::Imap { .. })));
    }

    #[test]
    fn fallback_does_not_infer_api_sign_in_from_a_generic_suffix() {
        for host in [
            "company-mail.protection.outlook.com",
            "relay.googlemail.com",
        ] {
            assert!(protocols(host).iter().all(|protocol| !matches!(
                protocol,
                Protocol::MicrosoftGraph | Protocol::GmailApi
            )));
        }
    }

    #[test]
    fn exchanges_follow_dns_preference_and_normalize_duplicates() {
        let hosts = ordered_hosts(vec![
            (30, "alt1.aspmx.l.google.com.".into()),
            (20, "SMTP.GOOGLE.COM.".into()),
            (10, "smtp.google.com".into()),
        ]);
        assert_eq!(hosts, ["smtp.google.com", "alt1.aspmx.l.google.com"]);
        let (options, _) = direct_provider(&hosts).expect("Google Workspace");
        assert!(
            matches!(&options[0].source, DiscoverySource::MxLookup { mx_domain } if mx_domain == "smtp.google.com")
        );
    }

    #[test]
    fn only_a_consistent_set_of_known_exchanges_can_skip_discovery() {
        for records in [
            vec![],
            vec![""],
            vec!["smtp.google.com.example.org"],
            vec!["mail.google.com"],
            vec!["company.mail.protection.outlook.com.example.org"],
            vec!["company-mail.protection.outlook.com"],
            vec!["company.mail.protection.outlook.com", "smtp.google.com"],
            vec!["gateway.example.org", "company.mail.protection.outlook.com"],
            vec!["smtp.google.com", "backup.example.org"],
        ] {
            let hosts: Vec<_> = records.into_iter().map(str::to_owned).collect();
            assert!(direct_provider(&hosts).is_none(), "{hosts:?}");
        }
    }

    #[tokio::test]
    async fn mixed_cloud_hosts_cannot_force_a_provider_during_fallback() {
        let hosts = vec![
            "tenant.mail.protection.outlook.com".into(),
            "aspmx.l.google.com".into(),
        ];
        let (options, provider) = fallback("example.org", "user@example.org", &hosts).await;
        assert!(options.is_empty());
        assert!(provider.is_none());
    }
}
