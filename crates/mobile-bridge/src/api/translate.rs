//! The text of a mail, taken out for translation and put back.
//!
//! The phone translates with the engine of the system, reached from Dart.
//! What that engine is given, and where its answers go, is decided here by
//! the same code as on the desktop: only the text of the mail changes, its
//! markup stays as it is.

/// The pieces of text of the mail `html` worth translating, in order.
pub fn translatable_segments(html: String) -> Vec<String> {
    rtsk::translate_html::text_segments(&html)
}

/// The mail `html` with each piece of text replaced by its translation, in
/// the order `translatable_segments` listed them. `None` when the
/// translations do not match the pieces one for one.
pub fn with_translated_text(html: String, translated: Vec<String>) -> Option<String> {
    rtsk::translate_html::with_translated_text(&html, &translated)
}
