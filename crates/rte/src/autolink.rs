//! Automatic links: web and email addresses written in the text become
//! links, the way Outlook and Apple Mail turn them blue as they are typed.
//!
//! Only addresses that cannot be mistaken for anything else are taken: a
//! URL that starts with `http://`, `https://` or `www.`, and an email
//! address. A bare domain such as `example.com` stays text, because file
//! names (`report.pdf`) and version numbers look the same.

use linkify::{LinkFinder, LinkKind};

use crate::document::{Document, StyledRun, isolate_runs};
use crate::operations::EditOp;

/// The href an address found in the text links to, or `None` when the
/// address is not one that is linked on its own.
fn href_for(kind: &LinkKind, address: &str) -> Option<String> {
    match kind {
        LinkKind::Url => {
            let lower = address.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                Some(address.to_owned())
            } else if lower.starts_with("www.") {
                Some(format!("https://{address}"))
            } else {
                None
            }
        }
        LinkKind::Email => Some(format!("mailto:{address}")),
        _ => None,
    }
}

/// Whether any run touching `[start..end)` is already a link or an image:
/// those are left as they are.
fn touches_closed_run(runs: &[StyledRun], start: usize, end: usize) -> bool {
    let mut position = 0;
    for run in runs {
        let run_end = position + run.char_len();
        if run_end > start && position < end && (run.link.is_some() || run.format.image.is_some()) {
            return true;
        }
        position = run_end;
    }
    false
}

/// Ops that turn the addresses written between `start` and `end` (character
/// offsets) of the block at `block_index` into links.
///
/// The scan starts at the beginning of the word holding `start`, so an
/// address whose end was just typed is found whole. Addresses that overlap
/// an existing link or an image are skipped. The block is replaced whole,
/// in one op that is its own undo, and every position stays where it is.
pub fn link_ops(doc: &Document, block_index: usize, start: usize, end: usize) -> Vec<EditOp> {
    let Some(block) = doc
        .block(block_index)
        .filter(|block| block.is_inline_block())
    else {
        return Vec::new();
    };
    let Some(runs) = block.runs() else {
        return Vec::new();
    };

    let chars: Vec<char> = runs.iter().flat_map(|run| run.text.chars()).collect();
    let end = end.min(chars.len());
    let mut from = start.min(end);
    while from > 0 && !chars[from - 1].is_whitespace() {
        from -= 1;
    }
    if from == end {
        return Vec::new();
    }
    let window: String = chars[from..end].iter().collect();

    let mut finder = LinkFinder::new();
    finder.url_must_have_scheme(false);
    let found: Vec<(usize, usize, String)> = finder
        .links(&window)
        .filter_map(|link| {
            let href = href_for(link.kind(), link.as_str())?;
            let link_start = from + window[..link.start()].chars().count();
            let link_end = link_start + link.as_str().chars().count();
            Some((link_start, link_end, href))
        })
        .filter(|(link_start, link_end, _)| !touches_closed_run(runs, *link_start, *link_end))
        .collect();
    replace_with_links(doc, block_index, found)
}

/// Ops that make `[start..end)` of the block at `block_index` a link to
/// `href`, whatever it was before.
pub fn set_link_ops(
    doc: &Document,
    block_index: usize,
    start: usize,
    end: usize,
    href: &str,
) -> Vec<EditOp> {
    if start >= end {
        return Vec::new();
    }
    replace_with_links(doc, block_index, vec![(start, end, href.to_owned())])
}

/// The block at `block_index`, its `(start, end, href)` ranges made links,
/// as one op replacing it whole.
fn replace_with_links(
    doc: &Document,
    block_index: usize,
    links: Vec<(usize, usize, String)>,
) -> Vec<EditOp> {
    let Some(block) = doc
        .block(block_index)
        .filter(|block| block.is_inline_block())
    else {
        return Vec::new();
    };
    if links.is_empty() {
        return Vec::new();
    }
    let len = block.char_len();
    let mut new = block.clone();
    let Some(new_runs) = new.runs_mut() else {
        return Vec::new();
    };
    for (link_start, link_end, href) in links {
        let range = isolate_runs(new_runs, link_start.min(len), link_end.min(len));
        for run in &mut new_runs[range] {
            run.link = Some(href.clone());
        }
    }
    vec![EditOp::ReplaceBlock {
        index: block_index,
        old: block.clone(),
        new,
    }]
}

/// The href an address typed by hand links to. One without a scheme gets
/// `mailto:` when it is an email address, `https://` otherwise.
pub fn normalize_href(address: &str) -> String {
    let address = address.trim();
    if address.contains("://") || address.to_ascii_lowercase().starts_with("mailto:") {
        address.to_owned()
    } else if address.contains('@') && !address.contains('/') {
        format!("mailto:{address}")
    } else {
        format!("https://{address}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Block, InlineStyle};

    fn doc_with(runs: Vec<StyledRun>) -> Document {
        Document::from_blocks(vec![Block::paragraph_of(runs)])
    }

    /// The links of the block after the ops, as (text, href) pairs.
    fn links_after(doc: &Document, start: usize, end: usize) -> Vec<(String, String)> {
        let mut doc = doc.clone();
        for op in link_ops(&doc, 0, start, end) {
            op.apply(&mut doc);
        }
        let mut links: Vec<(String, String)> = Vec::new();
        for run in doc.block(0).and_then(Block::runs).unwrap_or_default() {
            if let Some(href) = &run.link {
                match links.last_mut() {
                    Some((text, last)) if last == href => text.push_str(&run.text),
                    _ => links.push((run.text.clone(), href.clone())),
                }
            }
        }
        links
    }

    fn typed(text: &str) -> Vec<(String, String)> {
        let doc = doc_with(vec![StyledRun::plain(text)]);
        let end = text.chars().count();
        links_after(&doc, end.saturating_sub(1), end)
    }

    #[test]
    fn a_web_address_followed_by_a_space_becomes_a_link() {
        assert_eq!(
            typed("voir https://example.com/a?b=1 "),
            vec![(
                "https://example.com/a?b=1".to_owned(),
                "https://example.com/a?b=1".to_owned()
            )]
        );
    }

    #[test]
    fn www_links_to_https() {
        assert_eq!(
            typed("www.example.com "),
            vec![(
                "www.example.com".to_owned(),
                "https://www.example.com".to_owned()
            )]
        );
    }

    #[test]
    fn an_email_address_links_to_mailto() {
        assert_eq!(
            typed("jo@example.com "),
            vec![(
                "jo@example.com".to_owned(),
                "mailto:jo@example.com".to_owned()
            )]
        );
    }

    #[test]
    fn trailing_punctuation_stays_outside_the_link() {
        assert_eq!(
            typed("(see https://example.com). "),
            vec![(
                "https://example.com".to_owned(),
                "https://example.com".to_owned()
            )]
        );
    }

    #[test]
    fn bare_domains_and_file_names_stay_text() {
        assert!(typed("example.com ").is_empty());
        assert!(typed("report.pdf ").is_empty());
        assert!(typed("v2.3 ").is_empty());
    }

    #[test]
    fn only_the_word_just_ended_is_scanned() {
        // An address earlier in the line, left as text (its link was
        // undone), is not linked again by a later space.
        let text = "https://a.example.com then ";
        let doc = doc_with(vec![StyledRun::plain(text)]);
        let end = text.chars().count();
        assert!(links_after(&doc, end - 1, end).is_empty());
    }

    #[test]
    fn an_existing_link_is_left_alone() {
        let doc = doc_with(vec![
            StyledRun::linked(
                "https://example.com",
                InlineStyle::empty(),
                "https://other.example",
            ),
            StyledRun::plain(" "),
        ]);
        assert_eq!(
            links_after(&doc, 19, 20),
            vec![(
                "https://example.com".to_owned(),
                "https://other.example".to_owned()
            )]
        );
    }

    #[test]
    fn the_link_keeps_the_formatting_of_its_text() {
        let doc = doc_with(vec![
            StyledRun::styled("https://exa", InlineStyle::BOLD),
            StyledRun::plain("mple.com "),
        ]);
        let mut doc = doc.clone();
        for op in link_ops(&doc, 0, 19, 20) {
            op.apply(&mut doc);
        }
        let runs = doc.block(0).and_then(Block::runs).unwrap_or_default();
        assert_eq!(runs[0].style, InlineStyle::BOLD);
        assert_eq!(runs[0].link.as_deref(), Some("https://example.com"));
        assert_eq!(runs[1].link.as_deref(), Some("https://example.com"));
        assert_eq!(runs[2].link, None);
    }
}
