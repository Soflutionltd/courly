use mail_parser::{MessageParser, MimeHeaders as _};
use pst::write::{
    self, AttachmentContent, BatchMessage, EmbeddedMessage, NewAttachment, NewMessage, NewProperty,
    NewRecipient, NewValue, RecipientType,
};

use super::*;

fn message<'a>(subject: &'a str, id: &'a str) -> NewMessage<'a> {
    NewMessage {
        subject,
        sender_name: "Ann",
        sender_email: "ann@example.com",
        recipients: &[],
        body: "The body.",
        html_body: None,
        message_id: id,
        // 2022-06-18 04:26:40 UTC.
        delivery_time: 133_000_000_000_000_000,
        message_class: "IPM.Note",
        properties: &[],
    }
}

fn alone<'a>(message: NewMessage<'a>) -> BatchMessage<'a> {
    BatchMessage {
        message,
        attachments: &[],
    }
}

/// The messages of the folder called `name`: what the scan says and what
/// the read gives.
fn read_folder(source: &mut dyn MailSource, name: &str) -> Vec<(SourceMessage, Vec<u8>)> {
    let folders = source.folders().expect("folders");
    let folder = folders
        .iter()
        .find(|folder| folder.path.join("/") == name)
        .unwrap_or_else(|| panic!("no folder {name} in {folders:?}"));
    let scanned = source.scan(&folder.key).expect("scan");
    scanned
        .into_iter()
        .map(|message| match source.read(&folder.key, message.id) {
            Ok(Octets::Message(raw)) => (message, raw),
            other => panic!("the message reads: {other:?}"),
        })
        .collect()
}

#[test]
fn folders_keep_their_names_and_roles_and_only_mail_is_listed() {
    for format in [pst::Format::Unicode, pst::Format::Ansi] {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mail.pst");
        write::create_empty(&path, format).expect("create");
        let unread = [NewProperty::tagged(0x0E07, NewValue::Integer32(0))];
        let mut contact = message("A contact", "");
        contact.message_class = "IPM.Contact";
        let mut new = message("Unread", "<2@example.com>");
        new.properties = &unread;
        let batch = [
            alone(message("Read", "<1@example.com>")),
            alone(new),
            alone(contact),
        ];
        write::append(&path, &["Inbox", "Clients"], &batch).expect("append");

        let mut source = crate::open(&path).expect("open");
        let role = |source: &mut dyn MailSource, name: &str| {
            let folders = source.folders().expect("folders");
            folders
                .into_iter()
                .find(|f| f.path == [name])
                .expect("folder")
                .role
        };
        assert_eq!(role(source.as_mut(), "INBOX"), Some(Role::Inbox));
        assert_eq!(role(source.as_mut(), "Deleted Items"), Some(Role::Trash));
        let found = read_folder(source.as_mut(), "INBOX/Clients");
        let shown: Vec<(Option<&str>, bool, Option<i64>)> = found
            .iter()
            .map(|(m, _)| (m.message_id.as_deref(), m.seen, m.received_at))
            .collect();
        let at = Some(1_655_526_400);
        assert_eq!(
            shown,
            [
                (Some("<1@example.com>"), true, at),
                (Some("<2@example.com>"), false, at)
            ],
            "{format:?}"
        );
    }
}

#[test]
fn a_message_comes_out_with_its_text_people_and_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mail.pst");
    write::create_empty(&path, pst::Format::Unicode).expect("create");
    let people = [
        NewRecipient {
            name: "Zo\u{e9}, Paris",
            email: "zoe@example.com",
            recipient_type: RecipientType::To,
            ..Default::default()
        },
        NewRecipient {
            name: "",
            email: "copy@example.com",
            recipient_type: RecipientType::Cc,
            ..Default::default()
        },
    ];
    let mut sent = message("R\u{e9}union du 3 \u{20ac}", "<sent@example.com>");
    sent.recipients = &people;
    sent.html_body = Some("<p>Caf\u{e9} <img src=\"cid:logo@x\"></p>");
    sent.body = "Caf\u{e9}";
    let big: Vec<u8> = (0..60_000u32).map(|n| n.to_le_bytes()[0]).collect();
    let files = [
        NewAttachment {
            filename: "logo.png",
            mime_type: "image/png",
            content_id: Some("logo@x"),
            data: b"png",
            ..Default::default()
        },
        NewAttachment {
            filename: "Devis \u{e9}t\u{e9}.pdf",
            mime_type: "application/pdf",
            data: &big,
            ..Default::default()
        },
        NewAttachment {
            filename: "Forwarded",
            content: AttachmentContent::Message(Box::new(EmbeddedMessage {
                message: message("Inner", "<inner@example.com>"),
                attachments: vec![NewAttachment {
                    filename: "deep.txt",
                    mime_type: "text/plain",
                    data: b"found",
                    ..Default::default()
                }],
            })),
            ..Default::default()
        },
    ];
    let batch = [BatchMessage {
        message: sent,
        attachments: &files,
    }];
    write::append(&path, &["Sent Items"], &batch).expect("append");

    let mut source = OutlookFile::open(&path).expect("open");
    let (_, raw) = read_folder(&mut source, "Sent Items").remove(0);
    assert!(raw.is_ascii());
    let parsed = MessageParser::default().parse(&raw).expect("parse");
    assert_eq!(parsed.subject(), Some("R\u{e9}union du 3 \u{20ac}"));
    assert_eq!(parsed.message_id(), Some("sent@example.com"));
    assert_eq!(
        parsed.date().map(mail_parser::DateTime::to_timestamp),
        Some(1_655_526_400)
    );
    let first = |list: Option<&mail_parser::Address<'_>>| {
        let person = list.and_then(|list| list.first()).expect("someone");
        let part = |text: Option<&str>| text.unwrap_or_default().to_owned();
        (part(person.name()), part(person.address()))
    };
    assert_eq!(
        first(parsed.from()),
        ("Ann".into(), "ann@example.com".into())
    );
    assert_eq!(
        first(parsed.to()),
        ("Zo\u{e9}, Paris".into(), "zoe@example.com".into())
    );
    assert_eq!(
        first(parsed.cc()),
        (String::new(), "copy@example.com".into())
    );
    assert_eq!(
        parsed.body_text(0).as_deref().map(str::trim),
        Some("Caf\u{e9}")
    );
    assert!(
        parsed
            .body_html(0)
            .expect("html")
            .contains("Caf\u{e9} <img")
    );

    let named = |name: &str| {
        parsed
            .attachments()
            .find(|part| part.attachment_name() == Some(name))
            .unwrap_or_else(|| panic!("no attachment {name}"))
    };
    assert_eq!(named("logo.png").content_id(), Some("logo@x"));
    assert_eq!(named("Devis \u{e9}t\u{e9}.pdf").contents(), big);
    let inner = named("Forwarded.eml").message().expect("a message");
    assert_eq!(inner.subject(), Some("Inner"));
    let deep = inner.attachments().next().expect("its file");
    assert_eq!(
        (deep.attachment_name(), deep.contents()),
        (Some("deep.txt"), &b"found"[..])
    );
}

#[test]
fn a_received_message_keeps_its_own_headers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mail.pst");
    write::create_empty(&path, pst::Format::Unicode).expect("create");
    let kept = "Microsoft Mail Internet Headers Version 2.0\r\n\
        Received: from a.example\r\n\tby b.example; Sat, 18 Jun 2022 04:26:40 +0000\r\n\
        From: \"Jos\u{e9} B\" <jose@example.com>\r\n\
        Message-ID: <own@example.com>\r\n\
        Content-Type: multipart/mixed; boundary=\"gone\"\r\n\
        MIME-Version: 1.0\r\n\r\n--gone\r\nX-Part: 1\r\n";
    let properties = [NewProperty::tagged(0x007D, NewValue::Unicode(kept))];
    let mut received = message("Hello", "");
    received.properties = &properties;
    write::append(&path, &["Inbox"], &[alone(received)]).expect("append");

    let mut source = OutlookFile::open(&path).expect("open");
    let (scanned, raw) = read_folder(&mut source, "INBOX").remove(0);
    assert_eq!(scanned.message_id.as_deref(), Some("<own@example.com>"));
    let text = String::from_utf8(raw.clone()).expect("ascii");
    assert!(
        text.starts_with("Received: from a.example\r\n\tby b.example;"),
        "{text}"
    );
    assert!(!text.contains("gone") && !text.contains("X-Part"), "{text}");
    assert_eq!(text.matches("MIME-Version").count(), 1);
    let parsed = MessageParser::default().parse(&raw).expect("parse");
    let from = parsed.from().and_then(|list| list.first()).expect("from");
    assert_eq!(from.address(), Some("jose@example.com"));
    assert_eq!(parsed.subject(), Some("Hello"));
}

#[test]
fn a_message_without_an_id_gets_the_same_one_each_time() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mail.pst");
    write::create_empty(&path, pst::Format::Unicode).expect("create");
    let batch = [alone(message("One", "")), alone(message("Two", ""))];
    write::append(&path, &["Inbox"], &batch).expect("append");
    let ids = || {
        let mut source = OutlookFile::open(&path).expect("open");
        read_folder(&mut source, "INBOX")
            .into_iter()
            .map(|(scanned, raw)| {
                let id = scanned.message_id.expect("an id");
                assert!(
                    String::from_utf8_lossy(&raw).contains(&id),
                    "written in the message"
                );
                id
            })
            .collect::<Vec<_>>()
    };
    let first = ids();
    assert_ne!(first[0], first[1]);
    assert_eq!(ids(), first);
}

#[test]
fn a_file_that_is_not_outlook_s_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mail.pst");
    std::fs::write(&path, "not a data file").expect("write");
    assert!(crate::open(&path).is_err());
}
