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

/// Ops that keep an address link whole after text was typed against it or
/// inside it at `at`: "https://example.com/m" followed by "emo" is one
/// link to "https://example.com/memo", up to the next blank.
///
/// Only a link that shows its own address is followed: its text is the
/// URL or email it points to, give or take what was just typed. A link
/// written as words ("click here") keeps its text and its target. Trailing
/// punctuation stays outside, as when an address is first linked.
pub fn grow_ops(doc: &Document, block_index: usize, at: usize) -> Vec<EditOp> {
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
    let at = at.min(chars.len());
    let mut from = at;
    while from > 0 && !chars[from - 1].is_whitespace() {
        from -= 1;
    }
    let mut to = at;
    while to < chars.len() && !chars[to].is_whitespace() {
        to += 1;
    }
    if from == to {
        return Vec::new();
    }

    // The address link in the word: its range and its target.
    let mut linked: Option<(usize, usize, &str)> = None;
    let mut position = 0;
    for run in runs {
        let run_end = position + run.char_len();
        if run_end > from && position < to {
            if run.format.image.is_some() {
                return Vec::new();
            }
            if let Some(href) = run.link.as_deref() {
                match &mut linked {
                    Some((_, end, current)) if *current == href && *end == position => {
                        *end = run_end;
                    }
                    Some(_) => {}
                    None => linked = Some((position, run_end, href)),
                }
            }
        }
        position = run_end;
    }
    let Some((old_start, old_end, old_href)) = linked else {
        return Vec::new();
    };
    let old_text: String = chars[old_start..old_end].iter().collect();
    if !shows_an_address(&old_text, old_href) {
        return Vec::new();
    }

    let word: String = chars[from..to].iter().collect();
    let mut finder = LinkFinder::new();
    finder.url_must_have_scheme(false);
    let Some((start, end, href)) = finder.links(&word).find_map(|link| {
        let start = from + word[..link.start()].chars().count();
        let end = start + link.as_str().chars().count();
        (start < old_end && end > old_start)
            .then(|| href_for(link.kind(), link.as_str()).map(|href| (start, end, href)))
            .flatten()
    }) else {
        return Vec::new();
    };
    if (start, end, href.as_str()) == (old_start, old_end, old_href) {
        return Vec::new();
    }

    let len = block.char_len();
    let mut new = block.clone();
    let Some(new_runs) = new.runs_mut() else {
        return Vec::new();
    };
    let old = isolate_runs(new_runs, old_start.min(len), old_end.min(len));
    for run in &mut new_runs[old] {
        run.link = None;
    }
    let range = isolate_runs(new_runs, start.min(len), end.min(len));
    for run in &mut new_runs[range] {
        run.link = Some(href.clone());
    }
    vec![EditOp::ReplaceBlock {
        index: block_index,
        old: block.clone(),
        new,
    }]
}

/// Whether a link's text is an address and its target is a web or mail
/// address: the kind of link that follows its text as it is edited.
fn shows_an_address(text: &str, href: &str) -> bool {
    let lower = href.to_ascii_lowercase();
    let is_address_target = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:");
    if !is_address_target {
        return false;
    }
    let mut finder = LinkFinder::new();
    finder.url_must_have_scheme(false);
    finder.links(text).any(|link| {
        link.start() == 0
            && link.end() == text.len()
            && href_for(link.kind(), link.as_str()).is_some()
    })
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

    /// The links of the block after `grow_ops` at `at`.
    fn grown(runs: Vec<StyledRun>, at: usize) -> Vec<(String, String)> {
        let mut doc = doc_with(runs);
        for op in grow_ops(&doc, 0, at) {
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

    fn address(text: &str) -> StyledRun {
        StyledRun::linked(text, InlineStyle::empty(), text)
    }

    #[test]
    fn letters_typed_after_an_address_link_join_it() {
        let link = "https://github.com/example/m";
        assert_eq!(
            grown(vec![address(link), StyledRun::plain("emo")], 31),
            vec![(
                "https://github.com/example/memo".to_owned(),
                "https://github.com/example/memo".to_owned()
            )]
        );
    }

    #[test]
    fn letters_typed_inside_an_address_link_update_its_target() {
        assert_eq!(
            grown(vec![address("https://exaXmple.com")], 12),
            vec![(
                "https://exaXmple.com".to_owned(),
                "https://exaXmple.com".to_owned()
            )]
        );
        // The run took the old target when the letter was typed into it.
        assert_eq!(
            grown(
                vec![StyledRun::linked(
                    "https://exaXmple.com",
                    InlineStyle::empty(),
                    "https://example.com"
                )],
                12
            ),
            vec![(
                "https://exaXmple.com".to_owned(),
                "https://exaXmple.com".to_owned()
            )]
        );
    }

    #[test]
    fn a_blank_ends_the_link_and_punctuation_stays_out() {
        let link = "https://example.com";
        assert_eq!(
            grown(vec![address(link), StyledRun::plain(" next")], 24),
            vec![(link.to_owned(), link.to_owned())]
        );
        assert_eq!(
            grown(vec![address(link), StyledRun::plain(".")], 20),
            vec![(link.to_owned(), link.to_owned())]
        );
    }

    #[test]
    fn an_email_link_follows_its_text() {
        assert_eq!(
            grown(
                vec![
                    StyledRun::linked(
                        "jo@example.co",
                        InlineStyle::empty(),
                        "mailto:jo@example.co"
                    ),
                    StyledRun::plain("m"),
                ],
                14
            ),
            vec![(
                "jo@example.com".to_owned(),
                "mailto:jo@example.com".to_owned()
            )]
        );
    }

    #[test]
    fn a_link_written_as_words_is_left_alone() {
        assert_eq!(
            grown(
                vec![
                    StyledRun::linked("here", InlineStyle::empty(), "https://example.com"),
                    StyledRun::plain("s"),
                ],
                5
            ),
            vec![("here".to_owned(), "https://example.com".to_owned())]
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
