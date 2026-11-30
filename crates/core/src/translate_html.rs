//! The text of an HTML mail, taken out for translation and put back.
//!
//! A mail is translated one piece of text at a time: every tag, attribute,
//! style and image stays where it is, so the translated mail keeps its
//! layout. `text_segments` lists the pieces in document order and
//! `with_translated_text` writes the same document with each piece replaced.

use std::cell::RefCell;
use std::rc::Rc;

use lol_html::html_content::{ContentType, TextType};
use lol_html::{RewriteStrSettings, doc_text, rewrite_str};

/// The pieces of text of `html` worth translating, in document order:
/// entities decoded, surrounding white space left out. Text without a
/// letter (numbers, punctuation, spacing) is not listed.
pub fn text_segments(html: &str) -> Vec<String> {
    let segments = Rc::new(RefCell::new(Vec::new()));
    let collected = Rc::clone(&segments);
    // The rewritten document is the original: only the pieces are kept.
    let walked = walk(html, move |piece| {
        collected.borrow_mut().push(piece.to_owned());
        None
    });
    if walked.is_none() {
        return Vec::new();
    }
    segments.take()
}

/// `html` with each piece of text replaced by its translation, in the
/// order `text_segments` listed them. `None` when the translations do not
/// match the pieces one for one, or the document cannot be rewritten.
pub fn with_translated_text(html: &str, translated: &[String]) -> Option<String> {
    let next = Rc::new(RefCell::new(0_usize));
    let cursor = Rc::clone(&next);
    let missing = Rc::new(RefCell::new(false));
    let ran_out = Rc::clone(&missing);
    let translations = translated.to_vec();
    let rewritten = walk(html, move |_| {
        let mut index = cursor.borrow_mut();
        let translation = translations.get(*index).cloned();
        if translation.is_none() {
            *ran_out.borrow_mut() = true;
        }
        *index += 1;
        translation
    })?;
    let used = *next.borrow();
    (used == translated.len() && !*missing.borrow()).then_some(rewritten)
}

/// Rewrite `html`, handing each translatable piece of text to `replace`:
/// `Some` puts that text in its place, `None` leaves the piece as it is.
fn walk(html: &str, mut replace: impl FnMut(&str) -> Option<String> + 'static) -> Option<String> {
    // A text node can reach the handler in several chunks: they are held
    // back until the node is complete.
    let mut node = String::new();
    let settings =
        RewriteStrSettings::new().append_document_content_handler(doc_text!(move |chunk| {
            // Styles, scripts and the like are not prose.
            if chunk.text_type() != TextType::Data {
                return Ok(());
            }
            node.push_str(chunk.as_str());
            if !chunk.last_in_text_node() {
                chunk.remove();
                return Ok(());
            }
            let raw = std::mem::take(&mut node);
            let rewritten = translatable(&raw)
                .and_then(|piece| {
                    replace(&piece.text).map(|translation| {
                        format!(
                            "{}{}{}",
                            html_escape::encode_text(&piece.before),
                            html_escape::encode_text(&translation),
                            html_escape::encode_text(&piece.after)
                        )
                    })
                })
                .unwrap_or(raw);
            chunk.replace(&rewritten, ContentType::Html);
            Ok(())
        }));
    rewrite_str(html, settings)
        .map_err(|error| log::warn!("mail text could not be walked for translation: {error}"))
        .ok()
}

/// A text node split into what is translated and the white space around it.
struct Piece {
    before: String,
    text: String,
    after: String,
}

fn translatable(raw: &str) -> Option<Piece> {
    let decoded = html_escape::decode_html_entities(raw);
    let text = decoded.trim();
    if !text.chars().any(char::is_alphabetic) {
        return None;
    }
    let start = decoded.find(text)?;
    Some(Piece {
        before: decoded[..start].to_owned(),
        text: text.to_owned(),
        after: decoded[start + text.len()..].to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::{text_segments, with_translated_text};

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn pieces_come_out_in_order_without_markup() {
        let html = "<div><p>Hello <b>dear</b> friend,</p><p>See you soon.</p></div>";
        assert_eq!(
            text_segments(html),
            strings(&["Hello", "dear", "friend,", "See you soon."])
        );
    }

    #[test]
    fn styles_scripts_and_bare_numbers_are_left_out() {
        let html = "<style>p { color: red }</style><script>var a = 1;</script>\
                    <p>12,50 &euro;</p><p> - </p><p>Total</p>";
        assert_eq!(text_segments(html), strings(&["Total"]));
    }

    #[test]
    fn entities_are_decoded_for_the_translator() {
        let html = "<p>Fish &amp; chips&nbsp;</p>";
        assert_eq!(text_segments(html), strings(&["Fish & chips"]));
    }

    #[test]
    fn translations_take_the_place_of_the_text_and_markup_stays() {
        let html = r#"<div class="a"><p style="color:red">Hello <b>dear</b> friend,</p></div>"#;
        let translated = with_translated_text(html, &strings(&["Bonjour", "cher", "ami,"]));
        assert_eq!(
            translated.as_deref(),
            Some(r#"<div class="a"><p style="color:red">Bonjour <b>cher</b> ami,</p></div>"#)
        );
    }

    #[test]
    fn a_translation_cannot_inject_markup() {
        let translated = with_translated_text("<p>Hello</p>", &strings(&["<b>x</b> & y"]));
        assert_eq!(
            translated.as_deref(),
            Some("<p>&lt;b&gt;x&lt;/b&gt; &amp; y</p>")
        );
    }

    #[test]
    fn text_that_is_not_translated_is_kept_as_written() {
        let html = "<p>12,50 &euro;</p><p>Total</p>";
        let translated = with_translated_text(html, &strings(&["Somme"]));
        assert_eq!(
            translated.as_deref(),
            Some("<p>12,50 &euro;</p><p>Somme</p>")
        );
    }

    #[test]
    fn a_count_that_does_not_match_gives_nothing() {
        let html = "<p>Hello</p><p>World</p>";
        assert_eq!(with_translated_text(html, &strings(&["Bonjour"])), None);
        assert_eq!(
            with_translated_text(html, &strings(&["Bonjour", "Monde", "Encore"])),
            None
        );
    }

    #[test]
    fn a_mail_that_is_only_text_is_one_piece() {
        assert_eq!(text_segments("Hello there"), strings(&["Hello there"]));
        assert_eq!(
            with_translated_text("Hello there", &strings(&["Bonjour"])).as_deref(),
            Some("Bonjour")
        );
    }
}
