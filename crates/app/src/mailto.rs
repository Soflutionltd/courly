//! Incoming macOS mail links. Accept plain text only, never paths or actions.
use crate::pop_out::compose::{ComposeState, push_recipient, text_to_html};

#[derive(Clone, Default)]
pub struct Draft {
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: Option<String>,
    body: Option<String>,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mail link draft")
    }
}

// Decode once, after splitting fields. Unlike a form, a literal + is a plus.
fn decode(raw: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .ok()?;
    (!decoded.contains('\0')).then(|| decoded.into_owned())
}

fn addresses(raw: &str, list: &mut Vec<String>) -> Option<()> {
    let decoded = decode(raw)?;
    if decoded.chars().any(char::is_control) {
        return None;
    }
    for value in decoded.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (local, domain) = value.split_once('@')?;
        if local.is_empty()
            || domain.is_empty()
            || domain.contains('@')
            || value.len() > 320
            || value.contains([';', '<', '>', '"', '\\', ':'])
            || value.chars().any(char::is_whitespace)
            || list.len() >= 100
        {
            return None;
        }
        list.push(value.to_owned());
    }
    Some(())
}

impl Draft {
    pub(crate) fn queue(self, pending: &mut Vec<Self>) {
        if pending.len() < 8 {
            pending.push(self);
        }
    }

    pub(crate) fn parse(url: &str) -> Option<Self> {
        if url.len() > 64 * 1024 {
            return None;
        }
        let (scheme, rest) = url.split_once(':')?;
        if !scheme.eq_ignore_ascii_case("mailto") || rest.starts_with("//") {
            return None;
        }
        let rest = rest.split('#').next()?;
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut draft = Self::default();
        addresses(path, &mut draft.to)?;
        for field in query.split('&') {
            let Some((key, raw)) = field.split_once('=') else {
                continue;
            };
            match decode(key)?.to_ascii_lowercase().as_str() {
                "to" => addresses(raw, &mut draft.to)?,
                "cc" => addresses(raw, &mut draft.cc)?,
                "bcc" => addresses(raw, &mut draft.bcc)?,
                "subject" if draft.subject.is_none() => {
                    let subject = decode(raw)?;
                    if subject.chars().any(char::is_control) || subject.len() > 1024 {
                        return None;
                    }
                    draft.subject = Some(subject);
                }
                "body" if draft.body.is_none() => {
                    draft.body = Some(decode(raw)?.replace("\r\n", "\n").replace('\r', "\n"));
                }
                _ => {}
            }
        }
        Some(draft)
    }

    pub(crate) fn populate(self, mut state: ComposeState) -> ComposeState {
        for (emails, field) in [
            (self.to, &mut state.to),
            (self.cc, &mut state.cc),
            (self.bcc, &mut state.bcc),
        ] {
            for email in emails {
                push_recipient(field, None, email);
            }
        }
        state.show_cc = !state.cc.tokens.is_empty();
        state.show_bcc = !state.bcc.tokens.is_empty();
        if let Some(subject) = self.subject {
            state.subject = subject;
        }
        if let Some(body) = self.body {
            state.body = rte::EditorState::from_html(&text_to_html(&body));
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_decoded_once_and_all_recipients_are_visible() {
        let draft = Draft::parse(concat!(
            "MailTo:one+tag%40example.invalid,two@example.invalid?to=three%2Btag@example.invalid",
            "&CC=copy@example.invalid&Bcc=private@example.invalid",
            "&subject=R%C3%A9ponse%20%26%20%2520+&body=One%0D%0A%3Cb%3Etwo%3C%2Fb%3E%20%26%20%23",
            "&attach=file:///private.txt&from=forged@example.invalid&send=true"
        ))
        .expect("valid mail link");
        assert!(!format!("{draft:?}").contains("example.invalid"));
        let state = draft.populate(ComposeState::new(&[]));
        assert_eq!(state.to.tokens.len(), 3);
        assert_eq!(state.to.tokens[0].email, "one+tag@example.invalid");
        assert_eq!(state.to.tokens[2].email, "three+tag@example.invalid");
        assert!(state.show_cc && state.show_bcc);
        assert_eq!(state.cc.tokens[0].email, "copy@example.invalid");
        assert_eq!(state.bcc.tokens[0].email, "private@example.invalid");
        assert_eq!(state.subject, "Réponse & %20+");
        assert!(state.authored_plain_text().contains("One\n<b>two</b> & #"));
        assert!(state.attachments.is_empty());
        assert!(!state.sending);
    }

    #[test]
    fn supports_recipient_only_and_blank_drafts() {
        assert!(
            Draft::parse("mailto:")
                .expect("valid mail link")
                .to
                .is_empty()
        );
        assert_eq!(
            Draft::parse("mailto:test@example.invalid")
                .expect("valid mail link")
                .to,
            ["test@example.invalid"]
        );
        assert_eq!(
            Draft::parse("mailto:?subject=Test")
                .expect("valid mail link")
                .subject
                .as_deref(),
            Some("Test")
        );
    }

    #[test]
    fn rejects_other_schemes_and_header_injection() {
        for bad in [
            "https://example.invalid",
            "mailto://user@example.invalid",
            "mailto:a@b%0Abcc:c@d",
            "mailto:?cc=one@two%0D",
            "mailto:?subject=Hi%0D%0ABcc:other@example.invalid",
            "mailto:?body=%00",
            "mailto:?to=%FF",
            "mailto:?to=missing",
        ] {
            assert!(Draft::parse(bad).is_none());
        }
        assert!(Draft::parse(&format!("mailto:?body={}", "x".repeat(65536))).is_none());
    }
}
