//! Pre-send checks for missing attachments and empty subjects.
//!
//! Operates strictly on the user-authored plain text (caller excludes any
//! signature and quoted reply/forward text), the bare subject line, and the
//! count of explicit file attachments (pasted inline images do not count).

/// Warning surfaced in the confirmation dialog before sending a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendWarning {
    DeliveryUncertain,
    RecentlySent,
    /// The authored text mentions an attachment, yet no file is attached.
    MissingAttachment,
    /// The subject line is empty or whitespace-only.
    EmptySubject,
}

/// Inspect a message about to be sent and return every warning that applies.
///
/// An empty vector means the message can be sent immediately without prompting.
pub fn check_before_send(body: &str, subject: &str, attachment_count: usize) -> Vec<SendWarning> {
    let mut warnings = Vec::new();
    if attachment_count == 0 && mentions_attachment(body) {
        warnings.push(SendWarning::MissingAttachment);
    }
    if subject.trim().is_empty() {
        warnings.push(SendWarning::EmptySubject);
    }
    warnings
}

/// Single-word triggers (already lowercase and accent-folded).
const SINGLE_WORD_TRIGGERS: &[&str] = &[
    "pj",
    "jointe",
    "attached",
    "attachment",
    "attachments",
    "enclosed",
];

/// Multi-word triggers (already lowercase and accent-folded, split into words).
///
/// Bare "joint" is intentionally excluded from `SINGLE_WORD_TRIGGERS` because
/// phrases like "joint venture" and "point joint" false-positive; it only
/// triggers in the explicit attachment contexts below.
const PHRASE_TRIGGERS: &[&[&str]] = &[
    &["piece", "jointe"],
    &["pieces", "jointes"],
    &["en", "pj"],
    &["ci", "joint"],
    &["ci", "jointe"],
    &["ci", "joints"],
    &["ci", "jointes"],
    &["fichier", "joint"],
    &["document", "joint"],
    &["joint", "a", "ce", "mail"],
    &["joint", "au", "message"],
    &["en", "annexe"],
    &["je", "vous", "joins"],
    &["je", "t", "envoie", "le", "fichier"],
    &["find", "attached"],
    &["i", "ve", "attached"],
    &["see", "attached"],
];

fn mentions_attachment(body: &str) -> bool {
    let mut clause_tokens: Vec<String> = Vec::new();
    let mut current = String::new();

    for ch in body.chars() {
        if is_combining_mark(ch) {
            continue;
        }
        if ch.is_alphanumeric() {
            push_folded_lowercase(ch, &mut current);
            continue;
        }
        if !current.is_empty() {
            clause_tokens.push(std::mem::take(&mut current));
        }
        if is_clause_boundary(ch) {
            if clause_matches(&clause_tokens) {
                return true;
            }
            clause_tokens.clear();
        }
    }

    if !current.is_empty() {
        clause_tokens.push(current);
    }
    clause_matches(&clause_tokens)
}

fn clause_matches(tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return false;
    }
    if tokens
        .iter()
        .any(|token| SINGLE_WORD_TRIGGERS.contains(&token.as_str()))
    {
        return true;
    }
    PHRASE_TRIGGERS.iter().any(|phrase| {
        tokens.len() >= phrase.len()
            && tokens.windows(phrase.len()).any(|window| {
                window
                    .iter()
                    .zip(phrase.iter())
                    .all(|(token, expected)| token == expected)
            })
    })
}

fn is_clause_boundary(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '.' | '!' | '?' | ';' | ':')
}

fn is_combining_mark(ch: char) -> bool {
    matches!(ch, '\u{0300}'..='\u{036F}')
}

fn push_folded_lowercase(ch: char, out: &mut String) {
    for lower in ch.to_lowercase() {
        match lower {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => out.push('a'),
            'ç' => out.push('c'),
            'è' | 'é' | 'ê' | 'ë' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' => out.push('i'),
            'ñ' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => out.push('o'),
            'ù' | 'ú' | 'û' | 'ü' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            other => out.push(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // False-positive tests first.

    #[test]
    fn bare_joint_false_positives_do_not_trigger() {
        for body in [
            "We are launching a joint venture in Q3.",
            "Il faut reprendre le point joint sur le mur.",
            "Le joint de culasse est neuf.",
            "Merci de prévenir mon adjoint demain.",
            "Sa conjointe vient aussi au dîner.",
            "Il nous rejoint à midi.",
            "Deux ensembles disjoints.",
        ] {
            assert_eq!(
                check_before_send(body, "Sujet normal", 0),
                Vec::new(),
                "unexpected warning for: {body}"
            );
        }
    }

    #[test]
    fn partial_word_substrings_do_not_trigger() {
        for body in [
            "Il passe son BPJEPS cet été.",
            "L'OPJ a rédigé le procès-verbal.",
            "The cable got detached during shipping.",
            "An unattached garage on the lot.",
            "We reattached the bracket cleanly.",
            "The bug was disclosed last week.",
            "Le projet annexe démarre lundi.",
            "Voici le fichier. Joint venture à valider.",
        ] {
            assert_eq!(
                check_before_send(body, "Update", 0),
                Vec::new(),
                "unexpected warning for: {body}"
            );
        }
    }

    #[test]
    fn no_attachment_warning_when_a_file_is_attached() {
        assert_eq!(
            check_before_send("Veuillez trouver ci-joint la facture.", "Facture", 1),
            Vec::new()
        );
        assert_eq!(
            check_before_send("Please find attached the report.", "Report", 2),
            Vec::new()
        );
    }

    #[test]
    fn french_triggers_are_detected_case_and_accent_insensitively() {
        for body in [
            "Voici la pièce jointe demandée.",
            "PIECE JOINTE en attente.",
            "Voici la pie\u{0300}ce jointe (NFD).",
            "Voir les pièces jointes.",
            "Je mets le devis en pj.",
            "Merci de vérifier la PJ.",
            "Vous trouverez ci-joint le contrat.",
            "CI-JOINTE la fiche signée.",
            "Ci-joints les justificatifs.",
            "Ci-jointes les deux attestations.",
            "Le fichier joint résume tout.",
            "Merci de relire le document joint.",
            "Le relevé joint à ce mail est définitif.",
            "Le devis est joint au message.",
            "La facture est jointe pour validation.",
            "Le détail figure en annexe.",
            "Je vous joins le compte rendu.",
            "Je t'envoie le fichier tout de suite.",
            "Je t\u{2019}envoie le fichier maintenant.",
        ] {
            assert_eq!(
                check_before_send(body, "Dossier", 0),
                vec![SendWarning::MissingAttachment],
                "expected missing-attachment warning for: {body}"
            );
        }
    }

    #[test]
    fn english_triggers_are_detected_case_insensitively() {
        for body in [
            "The slide deck is attached.",
            "See the ATTACHMENT for details.",
            "Both attachments are ready.",
            "The signed NDA is enclosed.",
            "Please find attached the invoice.",
            "I've attached the PDF.",
            "I\u{2019}ve attached the updated spreadsheet.",
            "See attached for the numbers.",
        ] {
            assert_eq!(
                check_before_send(body, "Q4 review", 0),
                vec![SendWarning::MissingAttachment],
                "expected missing-attachment warning for: {body}"
            );
        }
    }

    #[test]
    fn empty_or_whitespace_subject_triggers_distinct_warning() {
        assert_eq!(
            check_before_send("Bonjour, on se voit demain ?", "", 0),
            vec![SendWarning::EmptySubject]
        );
        assert_eq!(
            check_before_send("Bonjour, on se voit demain ?", "   \t ", 1),
            vec![SendWarning::EmptySubject]
        );
    }

    #[test]
    fn both_warnings_can_fire_together() {
        assert_eq!(
            check_before_send("Voici la pièce jointe.", "", 0),
            vec![SendWarning::MissingAttachment, SendWarning::EmptySubject]
        );
    }
}
