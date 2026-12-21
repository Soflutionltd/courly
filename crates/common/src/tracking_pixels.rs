use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

/// Why an image was flagged as a likely tracking pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackingPixelReason {
    /// `width`/`height` HTML attributes are 0 or 1 (e.g., `<img width="1" height="1">`)
    TinyDimensions,
    /// Inline CSS sets dimensions to 0-1 px, `display:none`, or `visibility:hidden`
    HiddenByStyle,
    /// The image URL matches a known tracking-pixel domain or path pattern
    KnownTracker,
}

/// A single detected tracking pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackingPixelResult {
    pub url: String,
    pub reason: TrackingPixelReason,
}

// ---------------------------------------------------------------------------
// Regex patterns - compiled once via LazyLock
// ---------------------------------------------------------------------------

/// Matches `<img …>` tags (case-insensitive, non-greedy).
static IMG_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<img\b[^>]*>").expect("IMG_TAG_RE"));

/// Extracts the `src` attribute value from inside an `<img>` tag body.
static SRC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\bsrc\s*=\s*["']([^"']+)["']"#).expect("SRC_RE"));

/// Extracts the `width` HTML attribute (bare, not inside `style`).
static WIDTH_ATTR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\bwidth\s*=\s*["']?\s*([0-9]+)"#).expect("WIDTH_ATTR_RE"));

/// Extracts the `height` HTML attribute (bare, not inside `style`).
static HEIGHT_ATTR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\bheight\s*=\s*["']?\s*([0-9]+)"#).expect("HEIGHT_ATTR_RE"));

/// Extracts the `style` attribute value.
static STYLE_ATTR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\bstyle\s*=\s*["']([^"']*)["']"#).expect("STYLE_ATTR_RE"));

/// Matches `width` in CSS (e.g., `width:1px`, `width: 0`).
static CSS_WIDTH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bwidth\s*:\s*([0-9]+)\s*px").expect("CSS_WIDTH_RE"));

/// Matches `height` in CSS.
static CSS_HEIGHT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bheight\s*:\s*([0-9]+)\s*px").expect("CSS_HEIGHT_RE"));

/// Matches `display:none` in CSS.
static DISPLAY_NONE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bdisplay\s*:\s*none\b").expect("DISPLAY_NONE_RE"));

/// Matches `visibility:hidden` in CSS.
static VISIBILITY_HIDDEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bvisibility\s*:\s*hidden\b").expect("VISIBILITY_HIDDEN_RE"));

// ---------------------------------------------------------------------------
// Known tracker domain/path patterns
// ---------------------------------------------------------------------------

/// Exact path-prefix patterns checked with `contains` or `starts_with`.
const KNOWN_TRACKER_PATHS: &[&str] = &[
    "list-manage.com/track",
    "sendgrid.net/wf/open",
    "track.hubspot.com",
    "beacon.krxd.net",
    "mail.google.com/mail/u/0/images/cleardot.gif",
    // Outlook / Microsoft
    "tse-mercury.com",
];

/// Subdomain prefixes that strongly indicate tracking pixels.
const TRACKER_SUBDOMAINS: &[&str] = &["open.", "track.", "pixel.", "beacon.", "trk."];

/// Returns `true` if `url` matches a known tracking pixel domain or path.
/// Check whether a URL matches a known tracking domain or path pattern.
///
/// Used internally for tracking pixel detection, and externally by the
/// UI to annotate links from known trackers with visual indicators.
pub fn is_known_tracker(url: &str) -> bool {
    // Normalise for comparison.
    let lower = url.to_ascii_lowercase();

    for pattern in KNOWN_TRACKER_PATHS {
        if lower.contains(pattern) {
            return true;
        }
    }

    // Extract the host portion (between `://` and the next `/` or end).
    if let Some(after_scheme) = lower.split_once("://").map(|(_, rest)| rest) {
        let host = after_scheme.split('/').next().unwrap_or(after_scheme);
        for sub in TRACKER_SUBDOMAINS {
            if host.starts_with(sub) {
                return true;
            }
        }
    }

    false
}

// ---------------------------------------------------------------------------
// Dimension helpers
// ---------------------------------------------------------------------------

fn dimension(pattern: &Regex, source: &str) -> Option<u32> {
    pattern.captures(source)?.get(1)?.as_str().parse().ok()
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Return one result per suspected tracking pixel. The reader blocks by URL,
/// so a hidden responsive variant must not block a visible use of the same URL.
/// Known trackers and tiny beacons always stay blocked, even with duplicates.
pub fn detect_tracking_pixels_in_html(html: &str) -> Vec<TrackingPixelResult> {
    let mut visible = HashSet::new();
    let mut candidates = Vec::new();

    for img_match in IMG_TAG_RE.find_iter(html) {
        let tag = img_match.as_str();
        let Some(src) = SRC_RE.captures(tag).and_then(|caps| caps.get(1)) else {
            continue;
        };
        let url = src.as_str();
        let width = dimension(&WIDTH_ATTR_RE, tag);
        let height = dimension(&HEIGHT_ATTR_RE, tag);
        let style = STYLE_ATTR_RE
            .captures(tag)
            .and_then(|caps| caps.get(1))
            .map_or("", |value| value.as_str());
        let css_width = dimension(&CSS_WIDTH_RE, style);
        let css_height = dimension(&CSS_HEIGHT_RE, style);
        let tiny = |size| matches!(size, Some(0 | 1));
        let sized = width.is_some_and(|w| w > 1)
            && height.is_some_and(|h| h > 1)
            && !tiny(css_width)
            && !tiny(css_height);
        let reason = if is_known_tracker(url) {
            TrackingPixelReason::KnownTracker
        } else if tiny(width) && tiny(height) {
            TrackingPixelReason::TinyDimensions
        } else if DISPLAY_NONE_RE.is_match(style)
            || VISIBILITY_HIDDEN_RE.is_match(style)
            || (tiny(css_width) && tiny(css_height))
        {
            TrackingPixelReason::HiddenByStyle
        } else {
            if sized {
                visible.insert(url);
            }
            continue;
        };
        candidates.push((url, reason, sized));
    }

    candidates
        .into_iter()
        .filter(|(url, reason, sized)| {
            !(*sized && *reason == TrackingPixelReason::HiddenByStyle && visible.contains(url))
        })
        .map(|(url, reason, _)| TrackingPixelResult {
            url: url.to_owned(),
            reason,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_tiny_dimension_pixel() {
        let html = r#"<img src="https://example.com/logo.png" width="1" height="1">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::TinyDimensions);
        assert_eq!(results[0].url, "https://example.com/logo.png");
    }

    #[test]
    fn detects_zero_dimension_pixel() {
        let html = r#"<img width="0" height="0" src="https://example.com/t.gif">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::TinyDimensions);
    }

    #[test]
    fn detects_css_tiny_dimensions() {
        let html =
            r#"<img src="https://example.com/pixel.gif" style="width:1px;height:1px;border:0">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::HiddenByStyle);
    }

    #[test]
    fn detects_display_none() {
        let html = r#"<img src="https://example.com/pixel.gif" style="display:none" width="100" height="100">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::HiddenByStyle);
    }

    #[test]
    fn a_hidden_responsive_copy_does_not_block_the_visible_picture() {
        let large = r#"<img width="140" height="140" src="https://example.com/icon.jpg">"#;
        let small = r#"<img style="display:none" src="https://example.com/icon.jpg" width="100" height="100">"#;
        for html in [format!("{large}{small}"), format!("{small}{large}")] {
            assert!(detect_tracking_pixels_in_html(&html).is_empty());
        }
    }

    #[test]
    fn hidden_or_unsized_copies_do_not_establish_a_visible_picture() {
        let html = r#"
            <img width="140" height="140" style="visibility:hidden" src="https://example.com/icon">
            <img width="100" height="100" style="display:none" src="https://example.com/icon">
            <img src="https://example.com/icon">
        "#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .all(|pixel| pixel.reason == TrackingPixelReason::HiddenByStyle)
        );
    }

    #[test]
    fn responsive_copies_do_not_exempt_other_urls_or_beacons() {
        let html = r#"
            <img width="140" height="140" src="https://example.com/icon">
            <img width="100" height="100" style="display:none" src="https://example.com/icon?open=1">
            <img width="1" height="1" src="https://example.com/icon">
            <img style="width:1px;height:1px;display:none" width="100" height="100" src="https://example.com/icon">
            <img width="140" height="140" src="https://track.example.com/logo">
            <img width="100" height="100" style="display:none" src="https://track.example.com/logo">
        "#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 5);
        assert_eq!(results[0].url, "https://example.com/icon?open=1");
        assert_eq!(results[1].reason, TrackingPixelReason::TinyDimensions);
        assert_eq!(results[2].reason, TrackingPixelReason::HiddenByStyle);
        assert_eq!(results[3].reason, TrackingPixelReason::KnownTracker);
        assert_eq!(results[4].reason, TrackingPixelReason::KnownTracker);
    }

    #[test]
    fn detects_visibility_hidden() {
        let html = r#"<img src="https://example.com/pixel.gif" style="visibility: hidden">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::HiddenByStyle);
    }

    #[test]
    fn detects_known_tracker_mailchimp() {
        let html = r#"<img src="https://list-manage.com/track/open.php?u=abc&id=123" width="100" height="50">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::KnownTracker);
    }

    #[test]
    fn detects_known_tracker_sendgrid() {
        let html = r#"<img src="https://u123.ct.sendgrid.net/wf/open?upn=abc">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::KnownTracker);
    }

    #[test]
    fn detects_tracker_subdomain() {
        let html = r#"<img src="https://pixel.example.com/track.gif">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::KnownTracker);
    }

    #[test]
    fn detects_open_subdomain() {
        let html = r#"<img src="https://open.company.com/email/12345">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::KnownTracker);
    }

    #[test]
    fn ignores_normal_images() {
        let html = r#"<img src="https://example.com/photo.jpg" width="600" height="400">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert!(results.is_empty());
    }

    #[test]
    fn ignores_single_small_dimension() {
        // Only width=1 but height is normal - not a tracking pixel
        let html = r#"<img src="https://example.com/spacer.gif" width="1" height="20">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert!(results.is_empty());
    }

    #[test]
    fn ignores_img_without_src() {
        let html = r#"<img width="1" height="1">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert!(results.is_empty());
    }

    #[test]
    fn detects_multiple_pixels() {
        let html = r#"
            <img src="https://example.com/real.jpg" width="600" height="400">
            <img src="https://track.hubspot.com/e.gif">
            <img src="https://example.com/pix.gif" width="1" height="1">
        "#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].reason, TrackingPixelReason::KnownTracker);
        assert_eq!(results[1].reason, TrackingPixelReason::TinyDimensions);
    }

    #[test]
    fn case_insensitive_tag_and_attrs() {
        let html = r#"<IMG SRC="https://example.com/t.gif" WIDTH="1" HEIGHT="1">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::TinyDimensions);
    }

    #[test]
    fn detects_google_cleardot() {
        let html = r#"<img src="https://mail.google.com/mail/u/0/images/cleardot.gif">"#;
        let results = detect_tracking_pixels_in_html(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].reason, TrackingPixelReason::KnownTracker);
    }
}
