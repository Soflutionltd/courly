//! What a message's own headers say, and its line ends.

use mail_parser::{HeaderValue, MessageParser};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Headers {
    pub(crate) message_id: Option<String>,
    pub(crate) date: Option<i64>,
    /// What the program that kept the message noted in it.
    pub(crate) seen: Option<bool>,
}

/// `id` with its angle brackets, once; `None` when there is nothing in them.
pub(crate) fn bracketed(id: &str) -> Option<String> {
    let id = id
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim();
    (!id.is_empty()).then(|| format!("<{id}>"))
}

pub(crate) fn headers(raw: &[u8]) -> Headers {
    let Some(message) = MessageParser::default().parse_headers(raw) else {
        return Headers::default();
    };
    let mut seen = None;
    for header in message.headers() {
        let HeaderValue::Text(value) = header.value() else {
            continue;
        };
        if header.name().eq_ignore_ascii_case("status") {
            seen = Some(value.contains('R'));
        } else if header.name().eq_ignore_ascii_case("x-mozilla-status")
            && let Ok(bits) = u32::from_str_radix(value.trim(), 16)
        {
            // Thunderbird's MSG_FLAG_READ.
            seen = Some(bits & 1 != 0);
            break;
        }
    }
    Headers {
        message_id: message.message_id().and_then(bracketed),
        date: message.date().map(mail_parser::DateTime::to_timestamp),
        seen,
    }
}

/// `raw` with every line ending in CRLF.
pub(crate) fn with_crlf(raw: Vec<u8>) -> Vec<u8> {
    let lone = raw
        .iter()
        .enumerate()
        .filter(|(at, byte)| **byte == b'\n' && (*at == 0 || raw[at - 1] != b'\r'))
        .count();
    if lone == 0 {
        return raw;
    }
    let mut out = Vec::with_capacity(raw.len() + lone);
    for byte in raw {
        if byte == b'\n' && out.last() != Some(&b'\r') {
            out.push(b'\r');
        }
        out.push(byte);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_give_the_id_the_date_and_the_read_state() {
        let found = headers(
            b"Message-ID: <a@B.example>\r\nDate: Mon, 02 Dec 2024 10:00:00 +0000\r\nStatus: O\r\n\r\nbody",
        );
        assert_eq!(found.message_id.as_deref(), Some("<a@B.example>"));
        assert_eq!(found.date, Some(1_733_133_600));
        assert_eq!(found.seen, Some(false));
        assert_eq!(headers(b"X-Mozilla-Status: 0001\n\n").seen, Some(true));
        assert_eq!(headers(b"Subject: x\n\n").seen, None);
    }

    #[test]
    fn only_lone_line_feeds_change() {
        assert_eq!(with_crlf(b"a\nb\r\nc\n\n".to_vec()), b"a\r\nb\r\nc\r\n\r\n");
        assert_eq!(with_crlf(b"a\r\n".to_vec()), b"a\r\n");
    }
}
