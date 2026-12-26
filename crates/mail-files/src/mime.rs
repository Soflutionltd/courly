//! Writes a message as RFC 822 octets, all of them ASCII, from parts held
//! apart: Outlook keeps a message's text, attachments and addresses each in
//! their own place and not the message as it was sent.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

pub(crate) struct Address {
    pub(crate) name: String,
    pub(crate) email: String,
}

pub(crate) struct File {
    pub(crate) name: String,
    pub(crate) content_type: String,
    pub(crate) content_id: Option<String>,
    pub(crate) data: FileData,
}

pub(crate) enum FileData {
    Bytes(Vec<u8>),
    /// A message attached to the message, already written.
    Message(Vec<u8>),
}

/// The body's parts.
#[derive(Default)]
pub(crate) struct Body {
    pub(crate) text: Option<String>,
    pub(crate) html: Option<String>,
    pub(crate) files: Vec<File>,
}

/// A part: its `Content-*` header lines, then its encoded octets.
struct Part {
    head: String,
    body: Vec<u8>,
}

/// Longest run of UTF-8 in one encoded word, which may not pass 75
/// characters once encoded.
const ENCODED_WORD: usize = 42;

/// `text` as a header value can carry it.
pub(crate) fn header_text(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.bytes().all(|byte| (0x20..0x7f).contains(&byte)) && !text.contains("=?") {
        return text;
    }
    let mut words: Vec<String> = Vec::new();
    let mut run = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if run.len() + c.len_utf8() > ENCODED_WORD {
            words.push(encoded_word(&run));
            run.clear();
        }
        run.push(c);
    }
    if !run.is_empty() {
        words.push(encoded_word(&run));
    }
    words.join("\r\n ")
}

fn encoded_word(text: &str) -> String {
    format!("=?UTF-8?B?{}?=", STANDARD.encode(text))
}

/// `addresses` as a header value, one to a line.
pub(crate) fn header_addresses(addresses: &[Address]) -> String {
    addresses
        .iter()
        .map(|address| {
            let name = header_text(&address.name);
            if name.is_empty() {
                format!("<{}>", address.email)
            } else if name.starts_with("=?") {
                format!("{name} <{}>", address.email)
            } else {
                let quoted = name.replace('\\', "\\\\").replace('"', "\\\"");
                format!("\"{quoted}\" <{}>", address.email)
            }
        })
        .collect::<Vec<_>>()
        .join(",\r\n ")
}

fn base64_lines(data: &[u8]) -> Vec<u8> {
    // 57 octets make a 76-character line.
    let mut out = Vec::with_capacity(data.len() / 57 * 78 + 80);
    for line in data.chunks(57) {
        out.extend_from_slice(STANDARD.encode(line).as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out
}

fn text_part(subtype: &str, text: &str) -> Part {
    Part {
        head: format!(
            "Content-Type: text/{subtype}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n"
        ),
        body: base64_lines(text.as_bytes()),
    }
}

/// `;\r\n name=value` parameters giving a file's name: when it needs one,
/// the encoded form, first because some readers keep the first; then the
/// plain form for those that know no other.
fn name_parameter(parameter: &str, name: &str) -> String {
    use std::fmt::Write as _;
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\') {
                '_'
            } else {
                c
            }
        })
        .take(200)
        .collect();
    let plain: String = name
        .chars()
        .map(|c| if c.is_ascii() && c != '"' { c } else { '_' })
        .collect();
    let mut out = String::new();
    if plain != name {
        let _ = write!(out, ";\r\n {parameter}*=UTF-8''");
        for byte in name.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_') {
                out.push(char::from(byte));
            } else {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    let _ = write!(out, ";\r\n {parameter}=\"{plain}\"");
    out
}

/// `stated` when it is a plain media type a file can have; a file is never
/// a container whose inside a reader would look for.
fn media_type(stated: &str) -> &str {
    let token = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b'_'))
    };
    match stated.split_once('/') {
        Some((kind, subtype))
            if token(kind)
                && token(subtype)
                && !kind.eq_ignore_ascii_case("multipart")
                && !kind.eq_ignore_ascii_case("message") =>
        {
            stated
        }
        _ => "application/octet-stream",
    }
}

fn file_part(file: File, inline: bool) -> Part {
    let mut name = file.name;
    let (content_type, encoding, body) = match file.data {
        FileData::Bytes(data) => (
            media_type(&file.content_type).to_owned(),
            "base64",
            base64_lines(&data),
        ),
        FileData::Message(raw) => {
            if !name.to_ascii_lowercase().ends_with(".eml") {
                name.push_str(".eml");
            }
            let encoding = if raw.is_ascii() { "7bit" } else { "8bit" };
            ("message/rfc822".to_owned(), encoding, raw)
        }
    };
    let disposition = if inline { "inline" } else { "attachment" };
    let mut head = format!(
        "Content-Type: {content_type}{}\r\nContent-Transfer-Encoding: {encoding}\r\nContent-Disposition: {disposition}{}\r\n",
        name_parameter("name", &name),
        name_parameter("filename", &name),
    );
    if let Some(id) = file.content_id {
        head.push_str(&format!("Content-ID: <{id}>\r\n"));
    }
    Part { head, body }
}

/// Several parts as one. `boundaries` numbers them, so no two in a message
/// are alike, whatever its depth; the base64 around them cannot contain one.
fn container(subtype: &str, parts: Vec<Part>, boundaries: &mut u32) -> Part {
    *boundaries += 1;
    let boundary = format!("=_courly_import_{boundaries}");
    let mut body = Vec::new();
    for part in parts {
        body.extend_from_slice(format!("--{boundary}\r\n{}\r\n", part.head).as_bytes());
        body.extend_from_slice(&part.body);
        if !body.ends_with(b"\r\n") {
            body.extend_from_slice(b"\r\n");
        }
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Part {
        head: format!("Content-Type: multipart/{subtype};\r\n boundary=\"{boundary}\"\r\n"),
        body,
    }
}

/// The message with `headers` (whole lines, CRLF ended, without the
/// `Content-*` ones) and `body`.
pub(crate) fn message(headers: &str, body: Body, boundaries: &mut u32) -> Vec<u8> {
    let html = body.html.filter(|html| !html.trim().is_empty());
    let text = body
        .text
        .filter(|text| !text.trim().is_empty() || html.is_none());
    let (inline, attached): (Vec<File>, Vec<File>) = body.files.into_iter().partition(|file| {
        let shown = |id: &String| {
            html.as_ref()
                .is_some_and(|html| html.contains(&format!("cid:{id}")))
        };
        file.content_id.as_ref().is_some_and(shown)
    });
    let html = html.map(|html| {
        let page = text_part("html", &html);
        if inline.is_empty() {
            return page;
        }
        let mut parts = vec![page];
        parts.extend(inline.into_iter().map(|file| file_part(file, true)));
        container("related", parts, boundaries)
    });
    let shown = match (text, html) {
        (Some(text), Some(html)) => container(
            "alternative",
            vec![text_part("plain", &text), html],
            boundaries,
        ),
        (None, Some(html)) => html,
        (text, None) => text_part("plain", &text.unwrap_or_default()),
    };
    let whole = if attached.is_empty() {
        shown
    } else {
        let mut parts = vec![shown];
        parts.extend(attached.into_iter().map(|file| file_part(file, false)));
        container("mixed", parts, boundaries)
    };
    let mut raw = format!("{headers}MIME-Version: 1.0\r\n{}\r\n", whole.head).into_bytes();
    raw.extend_from_slice(&whole.body);
    raw
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_values_stay_ascii_and_on_short_lines() {
        assert_eq!(header_text("Plain  subject"), "Plain subject");
        assert_eq!(header_text("Injected\r\nBcc: x@y"), "Injected Bcc: x@y");
        let long = header_text(&"\u{e9}t\u{e9} ".repeat(40));
        assert!(long.is_ascii());
        assert!(long.split("\r\n").all(|line| line.len() <= 76));
        let address = |name: &str| {
            header_addresses(&[Address {
                name: name.into(),
                email: "a@example.com".into(),
            }])
        };
        assert_eq!(address("Doe, \"J\""), "\"Doe, \\\"J\\\"\" <a@example.com>");
        assert_eq!(address(""), "<a@example.com>");
    }

    #[test]
    fn a_file_never_passes_for_a_container() {
        assert_eq!(media_type("image/png"), "image/png");
        for stated in [
            "multipart/mixed",
            "message/rfc822",
            "text",
            "a/b\r\nX: y",
            "",
        ] {
            assert_eq!(media_type(stated), "application/octet-stream");
        }
    }
}
