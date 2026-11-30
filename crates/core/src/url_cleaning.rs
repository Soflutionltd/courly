use regex::Regex;
use std::sync::LazyLock;
use url::Url;

/// Tracking query parameter names to strip from URLs.
const TRACKING_PARAMS: &[&str] = &[
    // UTM
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "utm_id",
    // Facebook
    "fbclid",
    "fb_action_ids",
    "fb_action_types",
    "fb_ref",
    "fb_source",
    // Google
    "gclid",
    "gclsrc",
    "dclid",
    // Mailchimp
    "mc_cid",
    "mc_eid",
    // HubSpot
    "_hsenc",
    "_hsmi",
    "__hstc",
    "__hsfp",
    "__hssc",
    // Marketo
    "mkt_tok",
    // Drip
    "__s",
    // Vero
    "vero_id",
    "vero_conv",
    // Microsoft
    "msclkid",
];

/// Returns true if the given query parameter name is a known tracking parameter.
fn is_tracking_param(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    TRACKING_PARAMS.iter().any(|&p| p == lower)
}

/// Whether one `name=value` piece of a query string is a tracking parameter.
fn is_tracking_segment(segment: &str) -> bool {
    let raw_name = segment.split('=').next().unwrap_or(segment);
    url::form_urlencoded::parse(raw_name.as_bytes())
        .next()
        .is_some_and(|(name, _)| is_tracking_param(&name))
}

/// Strip known tracking query parameters from a URL string.
///
/// Only the tracking parameters are cut out; every other character of the
/// address is left exactly as it was written. A sign-in or reset link often
/// carries a token whose `+`, `%20` or `%2B` must reach the site untouched:
/// decoding and re-encoding the query would turn `+` into a space and open
/// another address than the one in the message.
///
/// Returns the original string unchanged if it is not an absolute URL or
/// carries no tracking parameter. Preserves fragments.
pub fn strip_tracking_params(url: &str) -> String {
    if Url::parse(url).is_err() {
        return url.to_owned();
    }
    let (before_fragment, fragment) = match url.find('#') {
        Some(at) => url.split_at(at),
        None => (url, ""),
    };
    let Some((base, query)) = before_fragment.split_once('?') else {
        return url.to_owned();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|segment| !is_tracking_segment(segment))
        .collect();
    if kept.len() == query.split('&').count() {
        return url.to_owned();
    }
    let mut cleaned = base.to_owned();
    if !kept.is_empty() {
        cleaned.push('?');
        cleaned.push_str(&kept.join("&"));
    }
    cleaned.push_str(fragment);
    cleaned
}

/// Check whether a URL contains any known tracking query parameters.
///
/// Returns `true` if the URL has at least one tracking parameter that
/// would be stripped by [`strip_tracking_params`]. Useful for annotating
/// links in the UI with a tracking indicator.
pub fn has_tracking_params(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    parsed
        .query_pairs()
        .any(|(name, _)| is_tracking_param(&name))
}

static HREF_RE: LazyLock<Regex> = LazyLock::new(|| {
    // Match href="..." or href='...' (case-insensitive on href).
    // Uses alternation instead of backreference (\2) since the regex crate
    // does not support backreferences.
    Regex::new(r#"(?i)(href\s*=\s*)(?:"([^"]*)"|'([^']*)')"#).expect("href regex should compile")
});

/// Strip tracking query parameters from all `href` attribute URLs in an HTML string.
///
/// Finds all `href="..."` (and `href='...'`) attributes and applies
/// [`strip_tracking_params`] to each URL value.
pub fn strip_tracking_params_from_html(html: &str) -> String {
    HREF_RE
        .replace_all(html, |caps: &regex::Captures<'_>| {
            let prefix = &caps[1]; // href=
            // Group 2 matched double-quoted URL, group 3 matched single-quoted URL
            let (quote, url) = if let Some(m) = caps.get(2) {
                ("\"", m.as_str())
            } else if let Some(m) = caps.get(3) {
                ("'", m.as_str())
            } else {
                return caps[0].to_string();
            };
            let cleaned = strip_tracking_params(url);
            format!("{prefix}{quote}{cleaned}{quote}")
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_query_string_unchanged() {
        let url = "https://example.com/path";
        assert_eq!(strip_tracking_params(url), url);
    }

    #[test]
    fn strips_utm_params() {
        let url = "https://example.com/page?utm_source=newsletter&utm_medium=email&id=42";
        let result = strip_tracking_params(url);
        assert_eq!(result, "https://example.com/page?id=42");
    }

    #[test]
    fn strips_all_params_removes_question_mark() {
        let url = "https://example.com/page?utm_source=newsletter&fbclid=abc123";
        let result = strip_tracking_params(url);
        assert_eq!(result, "https://example.com/page");
    }

    #[test]
    fn preserves_fragment() {
        let url = "https://example.com/page?utm_source=x&keep=1#section";
        let result = strip_tracking_params(url);
        assert_eq!(result, "https://example.com/page?keep=1#section");
    }

    #[test]
    fn strips_facebook_params() {
        let url = "https://example.com/?fbclid=abc&fb_action_ids=123&real=yes";
        let result = strip_tracking_params(url);
        assert_eq!(result, "https://example.com/?real=yes");
    }

    #[test]
    fn strips_hubspot_params() {
        let url = "https://example.com/?_hsenc=abc&_hsmi=def&__hstc=ghi&page=1";
        let result = strip_tracking_params(url);
        assert_eq!(result, "https://example.com/?page=1");
    }

    #[test]
    fn strips_microsoft_params() {
        let url = "https://example.com/?msclkid=abc&product=widget";
        let result = strip_tracking_params(url);
        assert_eq!(result, "https://example.com/?product=widget");
    }

    #[test]
    fn invalid_url_returned_unchanged() {
        let url = "not a url at all";
        assert_eq!(strip_tracking_params(url), url);
    }

    #[test]
    fn relative_url_returned_unchanged() {
        let url = "/path?utm_source=test";
        assert_eq!(strip_tracking_params(url), url);
    }

    #[test]
    fn html_href_stripping() {
        let html = r#"<a href="https://example.com/page?utm_source=email&id=5">Click</a>"#;
        let result = strip_tracking_params_from_html(html);
        assert_eq!(
            result,
            r#"<a href="https://example.com/page?id=5">Click</a>"#
        );
    }

    #[test]
    fn html_multiple_hrefs() {
        let html = r#"<a href="https://a.com/?fbclid=x">A</a> <a href="https://b.com/?ok=1">B</a>"#;
        let result = strip_tracking_params_from_html(html);
        assert_eq!(
            result,
            r#"<a href="https://a.com/">A</a> <a href="https://b.com/?ok=1">B</a>"#
        );
    }

    #[test]
    fn html_single_quote_href() {
        let html = "<a href='https://example.com/?utm_campaign=test'>Link</a>";
        let result = strip_tracking_params_from_html(html);
        assert_eq!(result, "<a href='https://example.com/'>Link</a>");
    }

    #[test]
    fn html_no_tracking_params_unchanged() {
        let html = r#"<a href="https://example.com/page?id=5">Click</a>"#;
        let result = strip_tracking_params_from_html(html);
        assert_eq!(result, html);
    }

    #[test]
    fn fragment_only_after_stripping() {
        let url = "https://example.com/page?utm_source=x#top";
        let result = strip_tracking_params(url);
        assert_eq!(result, "https://example.com/page#top");
    }

    /// A sign-in or reset token must reach the site byte for byte: `+` is
    /// not a space to put back, and an escape is not to be rewritten.
    #[test]
    fn what_is_kept_is_left_exactly_as_written() {
        let untouched = "https://example.com/reset?token=ab+cd%2Bef%20gh/ij==&next=%2Fhome";
        assert_eq!(strip_tracking_params(untouched), untouched);

        let tracked =
            "https://example.com/reset?utm_source=mail&token=ab+cd%2Bef%20gh/ij==&fbclid=z#a+b";
        assert_eq!(
            strip_tracking_params(tracked),
            "https://example.com/reset?token=ab+cd%2Bef%20gh/ij==#a+b"
        );
    }

    #[test]
    fn a_question_mark_in_the_fragment_is_not_a_query() {
        let url = "https://example.com/page#section?utm_source=x";
        assert_eq!(strip_tracking_params(url), url);
    }

    #[test]
    fn case_insensitive_param_matching() {
        let url = "https://example.com/?UTM_SOURCE=test&id=1";
        let result = strip_tracking_params(url);
        assert_eq!(result, "https://example.com/?id=1");
    }
}
