//! Signs that a message is not from who it says, or that one of its links
//! does not go where it says.
//!
//! The rules are deliberately few and strict: a warning shown on honest mail
//! teaches the reader to ignore warnings. A sender is reported only when
//!
//! 1. its domain is a near copy of one of the reader's own domains (a
//!    colleague's address with one letter changed),
//! 2. its display name shows an address of another domain than the one the
//!    message really comes from, or
//! 3. the receiving server says the message failed DMARC.
//!
//! A link is reported only when its visible text is itself a web address of
//! another site than the one the link opens.

use regex::Regex;
use std::sync::LazyLock;
use url::Url;

/// Why a sender should not be taken at its word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SenderWarning {
    /// The sender's domain looks like `resembles`, a domain of the reader.
    Lookalike { domain: String, resembles: String },
    /// The display name shows `shown`, an address of another domain than
    /// `actual`, the address the message comes from.
    NameShowsOtherAddress { shown: String, actual: String },
    /// The receiving server could not tie the message to `domain` (DMARC).
    Unverified { domain: String },
}

/// What a message says about its sender.
#[derive(Debug, Clone, Copy, Default)]
pub struct Sender<'a> {
    pub name: Option<&'a str>,
    pub address: Option<&'a str>,
    /// `Authentication-Results` header text of the receiving server.
    pub auth_results: Option<&'a str>,
}

/// A link whose visible text names another site than the one it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeceptiveLink {
    /// The site the text of the link shows.
    pub shown: String,
    /// The site the link opens.
    pub target: String,
}

/// The registrable domains the reader's own addresses live on, for the
/// lookalike check. Shared mailbox providers are left out: a stranger on a
/// domain close to `gmail.com` impersonates nobody the reader works with.
pub fn own_domains<'a>(addresses: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut domains: Vec<String> = addresses
        .into_iter()
        .filter_map(address_domain)
        .filter(|domain| !crate::sender_logo::MAILBOX_PROVIDERS.contains(&domain.as_str()))
        .collect();
    domains.sort();
    domains.dedup();
    domains
}

/// The most serious reason to doubt this sender, if there is one.
pub fn sender_warning(sender: Sender<'_>, own_domains: &[String]) -> Option<SenderWarning> {
    let address = sender.address?.trim().to_ascii_lowercase();
    let domain = address_domain(&address)?;

    if let Some(resembles) = own_domains
        .iter()
        .find(|own| is_lookalike(&domain, own.as_str()))
    {
        return Some(SenderWarning::Lookalike {
            domain,
            resembles: resembles.clone(),
        });
    }
    if let Some(shown) = sender.name.and_then(address_in_name)
        && address_domain(&shown).is_some_and(|shown_domain| shown_domain != domain)
    {
        return Some(SenderWarning::NameShowsOtherAddress {
            shown,
            actual: address,
        });
    }
    if dmarc_failed(sender.auth_results) {
        return Some(SenderWarning::Unverified { domain });
    }
    None
}

/// Every link of `html` whose text shows another site than it opens, with
/// the address it opens.
pub fn deceptive_links(html: &str) -> Vec<(Url, DeceptiveLink)> {
    ANCHOR_RE
        .captures_iter(html)
        .filter_map(|caps| {
            let href = caps.get(1).or_else(|| caps.get(2))?.as_str();
            let url = Url::parse(&decode_entities(href.trim())).ok()?;
            if !matches!(url.scheme(), "http" | "https") {
                return None;
            }
            let target = site_of(&url)?;
            let text = decode_entities(&TAG_RE.replace_all(caps.get(3)?.as_str(), ""));
            let shown = site_shown_by(text.trim())?;
            (shown != target).then_some((url, DeceptiveLink { shown, target }))
        })
        .collect()
}

static ANCHOR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<a\b[^>]*?\bhref\s*=\s*(?:"([^"]*)"|'([^']*)')[^>]*>(.*?)</a\s*>"#)
        .expect("anchor regex should compile")
});

static TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").expect("tag regex should compile"));

/// A link text that is nothing but a web address: `www.example.com`,
/// `https://example.com/login`. Prose that merely contains a dot is not.
static SHOWN_ADDRESS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:https?://)?(?:[a-z0-9-]+\.)+[a-z]{2,}(?:[/?#]\S*)?$")
        .expect("shown address regex should compile")
});

static NAME_ADDRESS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[a-z0-9._%+-]+@(?:[a-z0-9-]+\.)+[a-z]{2,}")
        .expect("name address regex should compile")
});

fn address_in_name(name: &str) -> Option<String> {
    NAME_ADDRESS_RE
        .find(name)
        .map(|found| found.as_str().to_ascii_lowercase())
}

/// The registrable domain of an email address (`a@mail.example.co.uk` gives
/// `example.co.uk`).
fn address_domain(address: &str) -> Option<String> {
    let (_, host) = address.trim().rsplit_once('@')?;
    let host = host.trim_end_matches('>').to_ascii_lowercase();
    psl::domain_str(&host).map(str::to_owned)
}

/// The site a URL opens: its registrable domain, or its host when it has
/// none (an IP address).
fn site_of(url: &Url) -> Option<String> {
    match url.host()? {
        url::Host::Domain(host) => {
            let host = host.to_ascii_lowercase();
            Some(psl::domain_str(&host).map_or(host.clone(), str::to_owned))
        }
        address => Some(address.to_string()),
    }
}

fn site_shown_by(text: &str) -> Option<String> {
    if !SHOWN_ADDRESS_RE.is_match(text) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let with_scheme = if lower.starts_with("http://") || lower.starts_with("https://") {
        lower
    } else {
        format!("https://{lower}")
    };
    let url = Url::parse(&with_scheme).ok()?;
    let host = url.host_str()?;
    // A name whose last label is no public suffix (`report.docx`) is a
    // file or a phrase, not a site.
    if !psl::suffix(host.as_bytes())?.is_known() {
        return None;
    }
    site_of(&url)
}

fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace('\u{a0}', " ")
        .replace('\u{200b}', "")
}

/// True when the receiving server recorded a DMARC failure and no pass.
fn dmarc_failed(auth_results: Option<&str>) -> bool {
    let Some(text) = auth_results else {
        return false;
    };
    let text = text.to_ascii_lowercase();
    let mut failed = false;
    for (index, _) in text.match_indices("dmarc=") {
        let starts_token = text[..index]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_ascii_alphanumeric());
        if !starts_token {
            continue;
        }
        let verdict = &text[index + "dmarc=".len()..];
        if verdict.starts_with("pass") {
            return false;
        }
        if verdict.starts_with("fail") {
            failed = true;
        }
    }
    failed
}

/// The shortest name worth guarding against a one-letter change: shorter
/// ones have honest neighbours everywhere.
const MIN_GUARDED_NAME: usize = 5;

/// True when `domain` is another domain than `own` that reads like it.
fn is_lookalike(domain: &str, own: &str) -> bool {
    if domain == own {
        return false;
    }
    if skeleton(domain) == skeleton(own) {
        return true;
    }
    let name_len = own.split('.').next().map_or(0, str::len);
    name_len >= MIN_GUARDED_NAME && within_one_edit(domain, own)
}

/// A domain with its look-alike characters folded together: `rn` reads as
/// `m`, `vv` as `w`, `0` as `o`, `1` and `i` as `l`.
fn skeleton(domain: &str) -> String {
    domain
        .replace("rn", "m")
        .replace("vv", "w")
        .chars()
        .map(|character| match character {
            '0' => 'o',
            '1' | 'i' => 'l',
            other => other,
        })
        .collect()
}

/// True when one insertion, deletion or substitution turns `a` into `b`.
fn within_one_edit(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let (short, long): (Vec<char>, Vec<char>) = (short.chars().collect(), long.chars().collect());
    if long.len() - short.len() > 1 {
        return false;
    }
    let prefix = short
        .iter()
        .zip(&long)
        .take_while(|(left, right)| left == right)
        .count();
    let suffix = short[prefix..]
        .iter()
        .rev()
        .zip(long[prefix..].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    long.len() - prefix - suffix <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own() -> Vec<String> {
        own_domains(["lea@courly-mail.example", "lea@gmail.com"])
    }

    fn sender<'a>(name: &'a str, address: &'a str, auth: Option<&'a str>) -> Sender<'a> {
        Sender {
            name: Some(name),
            address: Some(address),
            auth_results: auth,
        }
    }

    #[test]
    fn own_domains_leave_mailbox_providers_out() {
        assert_eq!(own(), vec!["courly-mail.example".to_string()]);
    }

    #[test]
    fn a_colleague_is_not_a_lookalike() {
        assert_eq!(
            sender_warning(sender("Marc", "marc@courly-mail.example", None), &own()),
            None
        );
    }

    #[test]
    fn one_changed_letter_is_a_lookalike() {
        for address in [
            "marc@courly-mai1.example",
            "marc@courlymail.example",
            "marc@courly-rnail.example",
            "marc@courly-mails.example",
        ] {
            assert!(
                matches!(
                    sender_warning(sender("Marc", address, None), &own()),
                    Some(SenderWarning::Lookalike { .. })
                ),
                "{address}"
            );
        }
    }

    #[test]
    fn an_unrelated_domain_is_not_a_lookalike() {
        assert_eq!(
            sender_warning(sender("Shop", "news@shop.example", None), &own()),
            None
        );
    }

    #[test]
    fn a_short_own_name_is_not_guarded_by_edit_distance() {
        let own = own_domains(["a@abc.example"]);
        assert_eq!(
            sender_warning(sender("X", "x@abd.example", None), &own),
            None
        );
    }

    #[test]
    fn a_name_showing_another_address_is_reported() {
        assert_eq!(
            sender_warning(
                sender("billing@bank.example", "x@elsewhere.example", None),
                &own()
            ),
            Some(SenderWarning::NameShowsOtherAddress {
                shown: "billing@bank.example".into(),
                actual: "x@elsewhere.example".into(),
            })
        );
    }

    #[test]
    fn a_name_showing_its_own_address_is_fine() {
        assert_eq!(
            sender_warning(
                sender("billing@bank.example", "billing@mail.bank.example", None),
                &own()
            ),
            None
        );
    }

    #[test]
    fn a_dmarc_failure_is_reported_unless_another_check_passed() {
        assert_eq!(
            sender_warning(
                sender(
                    "Bank",
                    "a@bank.example",
                    Some("mx.example; spf=pass; dmarc=fail action=none header.from=bank.example")
                ),
                &own()
            ),
            Some(SenderWarning::Unverified {
                domain: "bank.example".into()
            })
        );
        assert_eq!(
            sender_warning(
                sender(
                    "Bank",
                    "a@bank.example",
                    Some("mx; dmarc=fail header.from=bank.example; arc; dmarc=pass")
                ),
                &own()
            ),
            None
        );
        assert_eq!(
            sender_warning(
                sender("Bank", "a@bank.example", Some("mx; dkim=pass; spf=pass")),
                &own()
            ),
            None
        );
    }

    #[test]
    fn a_link_showing_another_site_is_deceptive() {
        let html = r#"<p><a href="https://login.example.net/a?x=1&amp;y=2"><b>www.example.org</b></a></p>"#;
        let links = deceptive_links(html);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0.as_str(), "https://login.example.net/a?x=1&y=2");
        assert_eq!(
            links[0].1,
            DeceptiveLink {
                shown: "example.org".into(),
                target: "example.net".into(),
            }
        );
    }

    #[test]
    fn a_link_showing_its_own_site_is_honest() {
        let html = r#"<a href="https://www.example.org/login">https://example.org/login</a>"#;
        assert!(deceptive_links(html).is_empty());
    }

    #[test]
    fn a_link_with_ordinary_words_is_honest() {
        let html = r#"<a href="https://click.example.net/x">Read the report.</a>
            <a href='https://click.example.net/y'>See version 2.0 now</a>
            <a href="https://click.example.net/z">report.docx</a>
            <a href="mailto:a@example.org">www.example.org</a>"#;
        assert_eq!(deceptive_links(html), Vec::new());
    }

    #[test]
    fn a_link_to_a_bare_ip_is_deceptive() {
        let html = r#"<a href="http://203.0.113.7/login">example.org</a>"#;
        let links = deceptive_links(html);
        assert_eq!(links[0].1.target, "203.0.113.7");
    }
}
