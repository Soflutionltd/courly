//! One Outlook item as the message it was: its own headers when it kept
//! them, headers from its properties when not (a sent message never had
//! any), and its text and files put back together.

use pst::rtf::{RtfBody, decompress_rtf, rtf_body, rtf_wraps_html};
use pst::{
    Attachment, AttachmentData, Message, NodeId, Properties, PropertyValue, Table, code_page,
};

use crate::SourceMessage;
use crate::mime::{self, Address, Body, File, FileData};
use crate::rfc822::bracketed;

const MESSAGE_CLASS: u16 = 0x001A;
const IMPORTANCE: u16 = 0x0017;
const SUBJECT: u16 = 0x0037;
const SUBMIT_TIME: u16 = 0x0039;
const HEADERS: u16 = 0x007D;
const RECIPIENT_TYPE: u16 = 0x0C15;
const DELIVERY_TIME: u16 = 0x0E06;
const MESSAGE_FLAGS: u16 = 0x0E07;
const MESSAGE_SIZE: u16 = 0x0E08;
const RTF_IN_SYNC: u16 = 0x0E1F;
const BODY: u16 = 0x1000;
const RTF: u16 = 0x1009;
const HTML: u16 = 0x1013;
const MESSAGE_ID: u16 = 0x1035;
const REFERENCES: u16 = 0x1039;
const IN_REPLY_TO: u16 = 0x1042;
const DISPLAY_NAME: u16 = 0x3001;
const EMAIL_ADDRESS: u16 = 0x3003;
const CREATION_TIME: u16 = 0x3007;
const SEARCH_KEY: u16 = 0x300B;
const ATTACH_SHORT_NAME: u16 = 0x3704;
const ATTACH_LONG_NAME: u16 = 0x3707;
const ATTACH_LONG_PATH: u16 = 0x370D;
const ATTACH_TYPE: u16 = 0x370E;
const ATTACH_CONTENT_ID: u16 = 0x3712;
const SMTP_ADDRESS: u16 = 0x39FE;
const INTERNET_CODE_PAGE: u16 = 0x3FDE;
const MESSAGE_CODE_PAGE: u16 = 0x3FFD;

/// What a scan reads of each item.
pub(super) const SCANNED: [u16; 11] = [
    MESSAGE_CLASS,
    SUBJECT,
    SUBMIT_TIME,
    HEADERS,
    DELIVERY_TIME,
    MESSAGE_FLAGS,
    MESSAGE_SIZE,
    MESSAGE_ID,
    CREATION_TIME,
    SEARCH_KEY,
    MESSAGE_CODE_PAGE,
];

/// Seconds from 1601, where Outlook's times start, to 1970.
const EPOCH: i64 = 11_644_473_600;
const FLAG_READ: i32 = 1;
/// Messages attached within attached messages, at most.
const MAX_NESTING: usize = 8;

/// An item's properties, their 8-bit text read in its code page.
struct Values<'a> {
    properties: &'a Properties,
    code_page: u32,
}

impl<'a> Values<'a> {
    fn new(properties: &'a Properties) -> Self {
        Self {
            properties,
            code_page: page(properties, MESSAGE_CODE_PAGE),
        }
    }

    fn text(&self, id: u16) -> String {
        self.properties
            .get(id)
            .map(|value| text(value, self.code_page))
            .unwrap_or_default()
    }

    fn first_text(&self, ids: &[u16]) -> String {
        ids.iter()
            .map(|id| self.text(*id).trim().to_owned())
            .find(|text| !text.is_empty())
            .unwrap_or_default()
    }

    fn number(&self, id: u16) -> Option<i32> {
        match self.properties.get(id) {
            Some(PropertyValue::Integer32(number)) => Some(*number),
            _ => None,
        }
    }

    fn bytes(&self, id: u16) -> Option<&'a [u8]> {
        match self.properties.get(id) {
            Some(PropertyValue::Binary(bytes)) => Some(bytes.buffer()),
            _ => None,
        }
    }

    fn date(&self) -> Option<i64> {
        [DELIVERY_TIME, SUBMIT_TIME, CREATION_TIME]
            .into_iter()
            .find_map(|id| match self.properties.get(id) {
                Some(PropertyValue::Time(ticks)) if *ticks > 0 => Some(ticks / 10_000_000 - EPOCH),
                _ => None,
            })
    }

    /// The first of `ids` that is an address and not a directory path.
    fn address(&self, ids: &[u16]) -> Option<String> {
        ids.iter()
            .map(|id| self.text(*id).trim().to_owned())
            .find(|text| is_address(text))
    }

    /// The message's id: the one it was sent with, else one made from what
    /// identifies the item in the file, the same at every import.
    fn message_id(&self, node: NodeId) -> String {
        if let Some(id) = clean_id(&self.text(MESSAGE_ID)) {
            return id;
        }
        let own = own_headers(&self.text(HEADERS));
        let sent = own
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("message-id"))
            .and_then(|(_, line)| clean_id(line.split_once(':')?.1));
        sent.unwrap_or_else(|| {
            let mut hasher = blake3::Hasher::new();
            match self.bytes(SEARCH_KEY) {
                Some(key) if !key.is_empty() => hasher.update(key),
                _ => hasher.update(&node.to_le_bytes()),
            };
            hasher.update(&self.date().unwrap_or_default().to_le_bytes());
            hasher.update(self.text(SUBJECT).as_bytes());
            format!(
                "<{}@outlook-import.invalid>",
                &hasher.finalize().to_hex()[..32]
            )
        })
    }
}

fn page(properties: &Properties, id: u16) -> u32 {
    match properties.get(id) {
        Some(PropertyValue::Integer32(page)) => u32::try_from(*page).unwrap_or_default(),
        _ => 0,
    }
}

fn text(value: &PropertyValue, code_page: u32) -> String {
    let mut text = match value {
        PropertyValue::Unicode(units) => String::from_utf16_lossy(units.buffer()),
        PropertyValue::String8(bytes) => code_page::decode(bytes.buffer(), code_page),
        _ => String::new(),
    };
    text.truncate(text.trim_end_matches('\0').len());
    text
}

fn is_address(text: &str) -> bool {
    text.len() <= 320
        && text.contains('@')
        && !text
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | ','))
}

/// `id` as one header token in angle brackets.
fn clean_id(id: &str) -> Option<String> {
    let id = bracketed(id.split_whitespace().next()?)?;
    id.bytes().all(|b| b.is_ascii_graphic()).then_some(id)
}

/// Mail, a receipt or a meeting request: anything Outlook lists among
/// messages, by its class.
pub(super) fn is_mail(properties: &Properties) -> bool {
    let class = Values::new(properties)
        .text(MESSAGE_CLASS)
        .to_ascii_lowercase();
    let is = |kind: &str| {
        class
            .strip_prefix(kind)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    class.is_empty()
        || class == "ipm"
        || [
            "ipm.note",
            "ipm.post",
            "ipm.schedule",
            "ipm.sharing",
            "ipm.recall",
            "report",
        ]
        .into_iter()
        .any(is)
}

pub(super) fn summary(node: NodeId, properties: &Properties) -> SourceMessage {
    let values = Values::new(properties);
    SourceMessage {
        id: node,
        received_at: values.date(),
        seen: values
            .number(MESSAGE_FLAGS)
            .is_none_or(|flags| flags & FLAG_READ != 0),
        size: values
            .number(MESSAGE_SIZE)
            .and_then(|size| u64::try_from(size).ok())
            .unwrap_or_default(),
        message_id: Some(values.message_id(node)),
        labels: Vec::new(),
    }
}

/// The header lines an item kept from its delivery, whole and in order,
/// each with its name. The ones describing the body's encoding are left
/// out: the body is encoded again.
fn own_headers(kept: &str) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in kept.lines() {
        if line.trim().is_empty() {
            if headers.is_empty() {
                continue;
            }
            // Past it are the headers of the body's own parts.
            break;
        }
        if line.starts_with([' ', '\t']) {
            if let Some((_, header)) = headers.last_mut() {
                header.push_str("\r\n");
                header.push_str(line);
            }
            continue;
        }
        let name = line
            .split_once(':')
            .map(|(name, _)| name)
            .filter(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_graphic()));
        // Outlook puts a line of its own on top of some.
        if let Some(name) = name {
            headers.push((name.to_owned(), line.to_owned()));
        }
    }
    let named = |wanted: &str| {
        headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(wanted))
    };
    if !named("from") {
        return Vec::new();
    }
    headers.retain(|(name, _)| {
        let name = name.to_ascii_lowercase();
        !name.starts_with("content-") && name != "mime-version"
    });
    headers
}

/// A kept header line as ASCII. One that lists people keeps its addresses
/// and has only their names encoded; any other is encoded whole.
fn ascii_line(name: &str, line: &str) -> String {
    const PEOPLE: [&str; 6] = ["from", "sender", "reply-to", "to", "cc", "bcc"];
    let Some((_, value)) = line.split_once(':').filter(|_| !line.is_ascii()) else {
        return line.to_owned();
    };
    if !PEOPLE
        .iter()
        .any(|people| name.eq_ignore_ascii_case(people))
    {
        return format!("{name}: {}", mime::header_text(value));
    }
    let mut out = format!("{name}:");
    let mut rest = value;
    while let Some(c) = rest.chars().next() {
        // A quoted name, a word, or one character of anything else.
        let quoted = (c == '"')
            .then(|| rest[1..].find('"').map(|end| end + 2))
            .flatten();
        let ends = |c: char| c.is_whitespace() || matches!(c, '<' | ',' | '"');
        let len = quoted.unwrap_or_else(|| match rest.find(ends) {
            Some(0) => c.len_utf8(),
            Some(end) => end,
            None => rest.len(),
        });
        let (part, after) = rest.split_at(len);
        if part.is_ascii() {
            out.push_str(part);
        } else {
            out.push_str(&mime::header_text(part.trim_matches('"')));
        }
        rest = after;
    }
    out
}

fn cell(table: &Table, row: &pst::Row, wanted: u16) -> Option<PropertyValue> {
    let column = table.columns().iter().position(|c| c.prop_id() == wanted)?;
    table.value(row, column)
}

/// The recipients of `kind`: 1 To, 2 Cc, 3 Bcc.
fn recipients(message: &Message, kind: i32, code_page: u32) -> Vec<Address> {
    let Some(table) = message.recipient_table() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for row in table.rows_matrix() {
        let stated = match cell(table, row, RECIPIENT_TYPE) {
            Some(PropertyValue::Integer32(stated)) => stated & 0xF,
            _ => 1,
        };
        if stated != kind {
            continue;
        }
        let get = |id: u16| {
            cell(table, row, id)
                .map(|value| text(&value, code_page).trim().to_owned())
                .unwrap_or_default()
        };
        let name = get(DISPLAY_NAME);
        let email = [get(SMTP_ADDRESS), get(EMAIL_ADDRESS), name.clone()]
            .into_iter()
            .find(|text| is_address(text));
        if let Some(email) = email {
            let name = if name == email { String::new() } else { name };
            found.push(Address { name, email });
        }
    }
    found
}

fn header_block(message: &Message, values: &Values<'_>, node: NodeId) -> String {
    let own = own_headers(&values.text(HEADERS));
    let mut block = String::new();
    for (name, line) in &own {
        block.push_str(&ascii_line(name, line));
        block.push_str("\r\n");
    }
    let mut add = |name: &str, value: String| {
        let kept = own.iter().any(|(own, _)| own.eq_ignore_ascii_case(name));
        if !kept && !value.is_empty() {
            block.push_str(name);
            block.push_str(": ");
            block.push_str(&value);
            block.push_str("\r\n");
        }
    };
    // Who it was sent on behalf of, then who sent it.
    let sender = values
        .address(&[0x5D02, 0x0065, 0x5D01, 0x0C1F, 0x0042, 0x0C1A])
        .map(|email| Address {
            name: Some(values.first_text(&[0x0042, 0x0C1A]))
                .filter(|name| *name != email)
                .unwrap_or_default(),
            email,
        });
    // A sender known only by name in a directory still shows.
    let from = sender.map_or_else(
        || mime::header_text(&values.first_text(&[0x0042, 0x0C1A])),
        |sender| mime::header_addresses(&[sender]),
    );
    add("From", from);
    let to = |kind| mime::header_addresses(&recipients(message, kind, values.code_page));
    add("To", to(1));
    add("Cc", to(2));
    add("Bcc", to(3));
    let subject = values.text(SUBJECT);
    // A subject may start with a mark saying how long its prefix is.
    let subject = match subject.strip_prefix('\u{1}') {
        Some(rest) => rest.chars().skip(1).collect(),
        None => subject,
    };
    add("Subject", mime::header_text(&subject));
    let date = values
        .date()
        .and_then(|seconds| jiff::Timestamp::from_second(seconds).ok())
        .and_then(|at| jiff::fmt::rfc2822::to_string(&at.to_zoned(jiff::tz::TimeZone::UTC)).ok());
    add("Date", date.unwrap_or_default());
    add("Message-ID", values.message_id(node));
    let ids = |id: u16| {
        values
            .text(id)
            .split_whitespace()
            .filter_map(clean_id)
            .collect::<Vec<_>>()
            .join("\r\n ")
    };
    add("In-Reply-To", ids(IN_REPLY_TO));
    add("References", ids(REFERENCES));
    let importance = match values.number(IMPORTANCE) {
        Some(0) => "low",
        Some(2) => "high",
        _ => "",
    };
    add("Importance", importance.to_owned());
    block
}

/// The item's text and HTML. An item whose only formatted text is Rich Text
/// gives the HTML that text wraps, or simple HTML of its own.
fn bodies(values: &Values<'_>) -> Body {
    let mut plain = Some(values.text(BODY)).filter(|text| !text.trim().is_empty());
    let mut html = match values.properties.get(HTML) {
        Some(PropertyValue::Binary(bytes)) => {
            let bytes = bytes.buffer();
            let stated = page(values.properties, INTERNET_CODE_PAGE);
            let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
            Some(match std::str::from_utf8(bytes) {
                // UTF-8 that is mislabelled shows garbled in the page it names.
                Ok(text) if !matches!(stated, 1200 | 1201) => text.to_owned(),
                _ => code_page::decode(bytes, stated),
            })
        }
        Some(other) => Some(text(other, values.code_page)),
        None => None,
    }
    .filter(|html| !html.trim().is_empty());
    let in_sync = !matches!(
        values.properties.get(RTF_IN_SYNC),
        Some(PropertyValue::Boolean(false))
    );
    if html.is_none()
        && (plain.is_none() || in_sync)
        && let Some(rtf) = values.bytes(RTF).and_then(decompress_rtf)
        && (plain.is_none() || rtf_wraps_html(&rtf))
    {
        match rtf_body(&rtf) {
            RtfBody::Html(found) => html = Some(found),
            RtfBody::Text(found) => plain = plain.or(Some(found)),
            RtfBody::None => {}
        }
    }
    Body {
        text: plain,
        html,
        files: Vec::new(),
    }
}

fn file(
    attachment: &Attachment,
    code_page: u32,
    depth: usize,
    boundaries: &mut u32,
) -> Option<File> {
    let values = Values {
        properties: attachment.properties(),
        code_page,
    };
    let name = values.first_text(&[ATTACH_LONG_NAME, ATTACH_SHORT_NAME, DISPLAY_NAME]);
    let name = if name.is_empty() {
        "attachment".to_owned()
    } else {
        name
    };
    let content_id = values.text(ATTACH_CONTENT_ID);
    let content_id = content_id.trim().trim_matches(['<', '>']);
    let plain_id = !content_id.is_empty() && content_id.bytes().all(|b| b.is_ascii_graphic());
    let (name, content_type, data) = match attachment.data() {
        Some(AttachmentData::Binary(bytes)) => {
            let bytes = FileData::Bytes(bytes.buffer().to_vec());
            (name, values.text(ATTACH_TYPE), bytes)
        }
        Some(AttachmentData::Message(inner)) => {
            if depth >= MAX_NESTING {
                return None;
            }
            let raw = write_nested(inner, 0, depth + 1, boundaries);
            (name, String::new(), FileData::Message(raw))
        }
        // A link to a file kept elsewhere: say where.
        None => {
            let link = values.first_text(&[ATTACH_LONG_PATH]);
            if link.is_empty() {
                return None;
            }
            let bytes = FileData::Bytes(link.into_bytes());
            (format!("{name}.txt"), "text/plain".to_owned(), bytes)
        }
    };
    Some(File {
        name,
        content_type,
        content_id: plain_id.then(|| content_id.to_owned()),
        data,
    })
}

fn files(
    message: &std::rc::Rc<Message>,
    code_page: u32,
    depth: usize,
    boundaries: &mut u32,
) -> Vec<File> {
    let Some(table) = message.attachment_table() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for row in table.rows_matrix() {
        match Attachment::read(std::rc::Rc::clone(message), row.id()) {
            Ok(attachment) => found.extend(file(&attachment, code_page, depth, boundaries)),
            // Its place is kept, so its loss shows in the message.
            Err(error) => {
                log::warn!("an Outlook attachment could not be read: {error}");
                found.push(File {
                    name: "unreadable-attachment.txt".into(),
                    content_type: "text/plain".into(),
                    content_id: None,
                    data: FileData::Bytes(
                        b"This attachment is damaged in the Outlook file and could not be imported.\r\n"
                            .to_vec(),
                    ),
                });
            }
        }
    }
    found
}

/// The message at `node` as RFC 822 octets.
pub(super) fn write(message: &std::rc::Rc<Message>, node: NodeId) -> Vec<u8> {
    write_nested(message, node, 0, &mut 0)
}

fn write_nested(
    message: &std::rc::Rc<Message>,
    node: NodeId,
    depth: usize,
    boundaries: &mut u32,
) -> Vec<u8> {
    let values = Values::new(message.properties());
    let headers = header_block(message, &values, node);
    let mut files = files(message, values.code_page, depth, boundaries);
    let class = values.text(MESSAGE_CLASS).to_ascii_lowercase();
    // A signed or encrypted message is one file holding the whole of it, as
    // it was sent.
    if class.starts_with("ipm.note.smime")
        && files.len() == 1
        && let FileData::Bytes(sealed) = &files[0].data
    {
        if class.contains("multipartsigned")
            && sealed
                .get(..13)
                .is_some_and(|start| start.eq_ignore_ascii_case(b"content-type:"))
        {
            let mut raw = format!("{headers}MIME-Version: 1.0\r\n").into_bytes();
            raw.extend_from_slice(sealed);
            return crate::rfc822::with_crlf(raw);
        }
        files[0].content_type = "application/pkcs7-mime".into();
    }
    let body = Body {
        files,
        ..bodies(&values)
    };
    mime::message(&headers, body, boundaries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_header_line_becomes_ascii_without_losing_its_addresses() {
        let people = ascii_line(
            "To",
            "To: \"B\u{e9}a, X\" <bea@example.com>, Zo\u{e9}<zoe@example.com>, \"Al\" <al@example.com>",
        );
        assert_eq!(
            people,
            "To: =?UTF-8?B?QsOpYSwgWA==?= <bea@example.com>, =?UTF-8?B?Wm/DqQ==?=<zoe@example.com>, \"Al\" <al@example.com>"
        );
        assert_eq!(
            ascii_line("Subject", "Subject: \"\u{e9}t\u{e9}\""),
            "Subject: =?UTF-8?B?IsOpdMOpIg==?="
        );
        assert_eq!(ascii_line("X", "X: a\r\n\tb"), "X: a\r\n\tb");
    }
}
