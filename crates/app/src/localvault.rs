//! LocalVault can only open a draft. No send capability and no file paths.
use crate::message::Message;
use crate::pop_out::compose::{AttachmentData, ComposeAttachment, ComposeState, text_to_html};
use iced::futures::{SinkExt, channel::mpsc::Sender};
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

use core_foundation::{base::TCFType, data::CFData};
use security_framework::os::macos::code_signing::{
    Flags, GuestAttributes, SecCode, SecRequirement,
};
use std::os::fd::AsRawFd;

// Identify the process at the other end of this exact connection. A PID or
// the socket filename alone would not prove who owns it.
fn trusted_peer(stream: &impl AsRawFd) -> bool {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both output pointers are writable and the socket is borrowed.
    if unsafe {
        libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) != 0 || uid != libc::geteuid()
    } {
        return false;
    }
    let mut token = [0u8; 32];
    let Ok(mut len) = libc::socklen_t::try_from(token.len()) else {
        return false;
    };
    // SAFETY: the descriptor stays live and len bounds the writable buffer.
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if status != 0 || len as usize != token.len() {
        return false;
    }
    let bytes = CFData::from_buffer(&token);
    let mut attrs = GuestAttributes::new();
    attrs.set_audit_token(bytes.as_concrete_TypeRef());
    let Ok(code) = SecCode::copy_guest_with_attribues(None, &attrs, Flags::NONE) else {
        return false;
    };
    let Ok(requirement) = r#"anchor apple generic and identifier "com.localvault.desktop" and certificate leaf[subject.OU] = "TB8CC687M3" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"#.parse::<SecRequirement>() else {
        return false;
    };
    code.check_validity(Flags::NONE, &requirement).is_ok()
}

#[derive(Clone)]
pub struct Request {
    pub(crate) draft: Draft,
    pub(crate) reply: mpsc::Sender<()>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalVault draft")
    }
}

#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    to: String,
    subject: String,
    body: String,
    attachment: Option<File>,
}

#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: String,
    contents: String,
}

// Keep the socket payload plain text. Only the official download address can
// become a link, never markup or a destination supplied by an account name.
const DOWNLOAD_PAGE: &str = "https://lobby.antoinep-templates.workers.dev/apps/localvault";

fn invitation_html(body: &str) -> String {
    let link = format!(r#"<a href="{DOWNLOAD_PAGE}">{DOWNLOAD_PAGE}</a>"#);
    // Older versions put the URL at the end of the first instruction.
    text_to_html(body)
        .replace(
            &format!("<div>{DOWNLOAD_PAGE}</div>"),
            &format!("<div>{link}</div>"),
        )
        .replace(
            &format!(" {DOWNLOAD_PAGE}</div>"),
            &format!(" {link}</div>"),
        )
}

impl Draft {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let draft: Self = serde_json::from_slice(bytes).ok()?;
        let (local, domain) = draft.to.split_once('@')?;
        if local.is_empty()
            || domain.is_empty()
            || domain.contains('@')
            || draft.to.len() > 320
            || draft.to.contains([',', ';', '<', '>', '"'])
            || draft
                .to
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
            || draft.subject.chars().any(char::is_control)
            || draft.subject.len() > 1024
            || draft.body.len() > 32 * 1024
            || draft.body.contains('\0')
        {
            return None;
        }
        if let Some(file) = &draft.attachment {
            if !file.name.ends_with(".localvault")
                || file.name.contains(['/', '\\', ':'])
                || file.name.chars().any(char::is_control)
                || file.name.starts_with('.')
                || file.contents.len() > 65536
            {
                return None;
            }
            let invitation: serde_json::Value = serde_json::from_str(&file.contents).ok()?;
            if invitation["kind"] != "localvault-invitation-1"
                || !invitation["email"]
                    .as_str()?
                    .eq_ignore_ascii_case(&draft.to)
                || !invitation["token"].as_str()?.starts_with("inv-")
            {
                return None;
            }
        }
        Some(draft)
    }

    pub(crate) fn populate(self, state: ComposeState) -> ComposeState {
        let mut state = state.with_recipient(self.to);
        state.subject = self.subject;
        state.body = rte::EditorState::from_html(&invitation_html(&self.body));
        if let Some(file) = self.attachment {
            state.attachments.push(ComposeAttachment {
                name: file.name,
                mime_type: "application/octet-stream".into(),
                data: AttachmentData::Memory(Arc::new(file.contents.into_bytes())),
                delivery: service_api::AttachmentDelivery::Attached,
                cloud_host: service_api::CloudAttachmentHost::Auto,
            });
        }
        state
    }
}

async fn read_draft(stream: &mut UnixStream) -> Option<Draft> {
    let len = stream.read_u32().await.ok()? as usize;
    if !(1..=196608).contains(&len) {
        return None;
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).await.ok()?;
    Draft::parse(&bytes)
}

async fn receive_verified(stream: &mut UnixStream, output: &mut Sender<Message>) -> Option<()> {
    let draft = read_draft(stream).await?;
    let (reply, mut opened) = mpsc::channel(1);
    output
        .send(Message::LocalVaultDraft(Request { draft, reply }))
        .await
        .ok()?;
    opened.recv().await?;
    stream.write_all(b"OPEN").await.ok()
}

pub(crate) fn subscription() -> iced::Subscription<Message> {
    iced::Subscription::run(|| {
        iced::stream::channel(1, async |mut output| {
            let Some(dir) = crate::APP_DATA_DIR.get() else {
                return;
            };
            let path = dir.join("lv-draft-v1.sock");
            if let Ok(meta) = path.symlink_metadata() {
                use std::os::unix::fs::FileTypeExt;
                if !meta.file_type().is_socket()
                    || !matches!(UnixStream::connect(&path).await,
                Err(ref e) if e.kind() == std::io::ErrorKind::ConnectionRefused)
                {
                    return;
                }
                if std::fs::remove_file(&path).is_err() {
                    return;
                }
            }
            let Ok(listener) = UnixListener::bind(&path) else {
                return;
            };
            while let Ok((mut stream, _)) = listener.accept().await {
                if !trusted_peer(&stream) {
                    continue;
                }
                let _ = tokio::time::timeout(Duration::from_secs(8), async {
                    receive_verified(&mut stream, &mut output).await
                })
                .await;
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn download_link_survives_the_editor_and_the_plain_text_version() {
        for prefix in ["", "1. Download LocalVault at "] {
            let body = format!("Hello\n\n{prefix}{DOWNLOAD_PAGE}\n2. Open the attachment.");
            let mut state = Draft {
                to: "team@example.invalid".into(),
                subject: "Invitation".into(),
                body,
                attachment: None,
            }
            .populate(ComposeState::new(&[]));
            state.signature =
                crate::pop_out::compose::HtmlBlock::signature("<p>Test signature</p>");
            let (html, text) = state.outgoing_body();
            for version in [state.body.to_html(), state.draft_html(), html] {
                assert!(version.contains(&format!(r#"href="{DOWNLOAD_PAGE}""#)));
                assert_eq!(version.matches("<a ").count(), 1);
            }
            assert_eq!(text.matches("Test signature").count(), 1);
            assert_eq!(text.matches(DOWNLOAD_PAGE).count(), 1);
            assert!(text.contains("2. Open the attachment."));
        }
    }

    #[test]
    fn invitation_text_cannot_supply_html_or_an_alternate_target() {
        let body = format!(
            "<a href=\"https://example.invalid\">Download</a>\n{DOWNLOAD_PAGE}.invalid\nhttps://example.invalid/{DOWNLOAD_PAGE}"
        );
        let editor = rte::EditorState::from_html(&invitation_html(&body));
        assert!(!editor.to_html().contains("<a "));
    }

    #[test]
    fn only_a_matching_invitation_can_be_attached() {
        let file = json!({"kind":"localvault-invitation-1","email":"a@example.invalid","token":"inv-example"}).to_string();
        let mut draft = json!({"to":"a@example.invalid","subject":"Invitation","body":"Hello <b>\n& welcome",
            "attachment":{"name":"Invitation.localvault","contents":file}});
        let parse = |value: &serde_json::Value| Draft::parse(value.to_string().as_bytes());
        let state = parse(&draft)
            .expect("valid invitation")
            .populate(ComposeState::new(&[]));
        assert_eq!(state.subject, "Invitation");
        assert!(state.authored_plain_text().contains("<b>"));
        assert_eq!(state.attachments.len(), 1);
        let AttachmentData::Memory(bytes) = &state.attachments[0].data else {
            panic!("expected memory")
        };
        assert_eq!(bytes.as_slice(), file.as_bytes());
        draft["to"] = json!("other@example.invalid");
        assert!(parse(&draft).is_none());
        draft["to"] = json!("a@example.invalid");
        draft["attachment"]["name"] = json!("../x.localvault");
        assert!(parse(&draft).is_none());
        draft["attachment"] = json!(null);
        assert!(parse(&draft).is_some());
        draft["subject"] = json!("Hello\r\nBcc: other@example.invalid");
        assert!(parse(&draft).is_none());
    }

    #[tokio::test]
    async fn a_complete_frame_waits_for_the_window_before_acknowledging() {
        use iced::futures::StreamExt;
        let (mut client, mut server) = UnixStream::pair().expect("socket pair");
        let (mut output, mut events) = iced::futures::channel::mpsc::channel(1);
        let frame =
            br#"{"to":"draft@example.invalid","subject":"Test","body":"Hi","attachment":null}"#;
        client
            .write_u32(u32::try_from(frame.len()).expect("small frame"))
            .await
            .expect("send length");
        client.write_all(frame).await.expect("write frame");
        let receive = receive_verified(&mut server, &mut output);
        let check = async {
            let Some(Message::LocalVaultDraft(request)) = events.next().await else {
                panic!("no request")
            };
            let mut ack = [0; 4];
            assert_eq!(
                client
                    .try_read(&mut ack)
                    .expect_err("no ack before window")
                    .kind(),
                std::io::ErrorKind::WouldBlock
            );
            request.reply.send(()).await.expect("signal opened");
            client
                .read_exact(&mut ack)
                .await
                .expect("read confirmation");
            assert_eq!(&ack, b"OPEN");
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(receive, check)
        })
        .await
        .expect("ack timeout");
        assert_eq!(result, Some(()));
    }

    #[tokio::test]
    async fn refuses_unsigned_peers_and_oversized_frames() {
        let (mut client, mut server) = UnixStream::pair().expect("socket pair");
        assert!(!trusted_peer(&client));
        client.write_u32(u32::MAX).await.expect("oversize length");
        assert!(read_draft(&mut server).await.is_none());
    }
}
