//! Mail addresses a mail client wrote in angle brackets without escaping
//! them, as the Orange mobile app does above the message it quotes:
//! "De: Ann <ann@example.com>". HTML takes the address for a tag, so it
//! vanishes from the page and the rest of the mail ends up inside it.

use std::borrow::Cow;

/// The longest address SMTP allows, written twice as Exchange does, with
/// room for the punctuation around it.
const LONGEST_TAG: usize = 600;

/// `html` with every address written as a tag turned back into text.
pub(crate) fn escape(html: &str) -> Cow<'_, str> {
    let mut escaped = String::new();
    let mut copied = 0;
    for (open, _) in html.match_indices('<') {
        let inside = &html.as_bytes()[open + 1..];
        let Some(length) = inside
            .iter()
            .take(LONGEST_TAG)
            .position(|&byte| byte == b'>' || byte == b'<')
            .filter(|&end| inside[end] == b'>')
        else {
            continue;
        };
        let close = open + 1 + length;
        let Some(address) = address_in(&html[open + 1..close]) else {
            continue;
        };
        escaped.push_str(&html[copied..open]);
        escaped.push_str("&lt;");
        escaped.push_str(&address);
        escaped.push_str("&gt;");
        copied = close + 1;
    }
    if copied == 0 {
        return Cow::Borrowed(html);
    }
    escaped.push_str(&html[copied..]);
    Cow::Owned(escaped)
}

/// The address the inside of a tag spells: as it was written,
/// `ann@example.com`, or as Exchange stores it once it has read it as a tag
/// with one attribute, `ann example.com="example.com"`.
fn address_in(tag: &str) -> Option<String> {
    let tag = tag.trim();
    let (local, domain) = if let Some(parts) = tag.split_once('@') {
        parts
    } else {
        let (local, attribute) = tag.split_once(' ')?;
        let (name, value) = attribute.trim().split_once('=')?;
        (value.trim_matches('"') == name).then_some((local, name))?
    };
    (is_local_part(local) && is_domain(domain)).then(|| format!("{local}@{domain}"))
}

fn is_local_part(local: &str) -> bool {
    local.starts_with(|c: char| c.is_ascii_alphanumeric())
        && local
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
}

fn is_domain(domain: &str) -> bool {
    domain.contains('.')
        && domain.split('.').all(|label| {
            !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_written_as_a_tag_becomes_text_again() {
        assert_eq!(
            escape("De: Ann <ann.b-c@example.com><br>Hello"),
            "De: Ann &lt;ann.b-c@example.com&gt;<br>Hello"
        );
        assert_eq!(
            escape(r#"De: Ann <ann mail.example.com="mail.example.com"><br>À: é <bob@x.fr>"#),
            "De: Ann &lt;ann@mail.example.com&gt;<br>À: é &lt;bob@x.fr&gt;"
        );
    }

    #[test]
    fn real_markup_is_left_as_written() {
        for html in [
            r#"<a href="mailto:ann@example.com">ann@example.com</a>"#,
            r#"<img src="cid:logo@example.com"><br id="x"><p>1 < 2 and 3 > 2</p>"#,
            r#"<input disabled="disabled"><o:p></o:p><!-- ann@example.com -->"#,
            "&lt;ann@example.com&gt; <ann@example.com",
        ] {
            assert!(matches!(escape(html), Cow::Borrowed(_)), "{html}");
        }
    }
}
