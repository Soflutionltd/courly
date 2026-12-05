//! Capital letter at the start of a sentence, as macOS puts one in Mail and
//! Notes: the first letter typed at the start of a paragraph, or after a
//! full stop, a question mark or an exclamation mark and a space.
//!
//! The editor is not an AppKit text view, so the system setting does not
//! reach it: the editor does it itself, behind a switch the app sets from
//! its own setting.

use std::sync::atomic::{AtomicBool, Ordering};

/// Off until the app turns it on from its setting.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Whether typed sentences start with a capital letter.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Turn the capital letter at the start of sentences on or off, for every
/// editor.
pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Words a full stop ends without ending the sentence, lowercased.
const ABBREVIATIONS: &[&str] = &[
    "approx", "av", "bd", "ca", "cf", "cie", "dr", "env", "etc", "ex", "me", "mlle", "mm", "mme",
    "no", "pr", "ref", "réf", "st", "ste", "tel", "tél", "vs",
];

/// Closing marks that may stand between the end of a sentence and the
/// space after it: `« Merci. » Je`.
const CLOSERS: &[char] = &['»', '"', '”', '’', '\'', ')', ']'];

/// Whether a letter typed after `before`, the text of its paragraph up to
/// the caret, starts a sentence.
pub fn starts_sentence(before: &str) -> bool {
    let trimmed = before.trim_end();
    if trimmed.is_empty() {
        return true;
    }
    // The letter starts a word: a space stands between it and the sentence
    // before.
    if trimmed.len() == before.len() {
        return false;
    }
    let ended = trimmed.trim_end_matches(|c: char| CLOSERS.contains(&c) || c.is_whitespace());
    match ended.chars().last() {
        Some('?' | '!') => true,
        Some('.') => full_stop_ends_sentence(&ended[..ended.len() - 1]),
        _ => false,
    }
}

/// Whether the full stop after `before` ends a sentence rather than an
/// abbreviation, an initial or an ellipsis.
fn full_stop_ends_sentence(before: &str) -> bool {
    // ".." or "...": an ellipsis, often inside a sentence in French.
    if before.ends_with('.') {
        return false;
    }
    let word: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let mut letters = word.chars();
    match (letters.next(), letters.next()) {
        // "Salut ." or "(voir plus bas).": a stop after a space or a
        // closing mark ends the sentence.
        (None, _) => true,
        // "J. Dupont", "p. ex.", "e.g.": an initial or a short form.
        (Some(first), None) => first.is_numeric(),
        _ => !ABBREVIATIONS.contains(&word.to_lowercase().as_str()),
    }
}

/// The capital form of `typed` when it is one lowercase letter with a
/// single-letter capital ("ß" has none).
pub fn capital_of(typed: &str) -> Option<char> {
    let mut chars = typed.chars();
    let letter = chars.next()?;
    if chars.next().is_some() || !letter.is_lowercase() {
        return None;
    }
    let mut upper = letter.to_uppercase();
    let capital = upper.next()?;
    upper.next().is_none().then_some(capital)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paragraph_starts_a_sentence() {
        assert!(starts_sentence(""));
        assert!(starts_sentence("  "));
    }

    #[test]
    fn a_stop_a_question_or_an_exclamation_ends_one() {
        assert!(starts_sentence("Bonjour. "));
        assert!(starts_sentence("Vous venez ? "));
        assert!(starts_sentence("Merci ! "));
        assert!(starts_sentence("Il a dit « Merci. » "));
        assert!(starts_sentence("Rendez-vous en 2026. "));
        assert!(starts_sentence("Salut . "));
        assert!(starts_sentence("Voir la pièce jointe (page 2). "));
    }

    #[test]
    fn inside_a_word_or_a_sentence_nothing_changes() {
        assert!(!starts_sentence("Bonjour"));
        assert!(!starts_sentence("Bonjour, "));
        assert!(!starts_sentence("lavilla."));
        assert!(!starts_sentence("Bonjour."));
    }

    #[test]
    fn abbreviations_initials_and_ellipses_do_not_end_a_sentence() {
        assert!(!starts_sentence("Les draps, les serviettes, etc. "));
        assert!(!starts_sentence("Voir cf. "));
        assert!(!starts_sentence("Bonjour M. "));
        assert!(!starts_sentence("Écrire à J. "));
        assert!(!starts_sentence("un fruit, p. ex. "));
        assert!(!starts_sentence("Bon... "));
        assert!(!starts_sentence("Rendez-vous Mme. "));
    }

    #[test]
    fn only_one_lowercase_letter_gets_a_capital() {
        assert_eq!(capital_of("e"), Some('E'));
        assert_eq!(capital_of("é"), Some('É'));
        assert_eq!(capital_of("E"), None);
        assert_eq!(capital_of("1"), None);
        assert_eq!(capital_of("ab"), None);
        assert_eq!(capital_of("ß"), None);
    }
}
