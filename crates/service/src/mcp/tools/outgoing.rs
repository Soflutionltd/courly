//! What an assistant's mail carries besides its text, laid out exactly as
//! the compose window lays it out (`rte::mail_html`, the code the Send
//! button runs): the account's default signature in a draft it writes, and
//! on sending the mail font, paragraphs without margins, plain links, the
//! signature kept apart by two blank lines, and the signature's images
//! moved into inline parts.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use db::db::queries_extra::html_to_plain_text;
use rte::MailFont;
use rte::mail_html::{
    DraftSections, extract_data_images, join_draft, mail_signature, outgoing_html, pin_image_sizes,
    split_draft,
};
use service_api::{PlanId, SendAttachmentSource, SendWireAttachment};

use super::{ToolError, read, read_db};
use crate::boot::BootSharedState;

/// Whether a signature shows anything: an image, or some text. The compose
/// window drops one that shows nothing, and so is it dropped here.
fn shows_something(html: &str) -> bool {
    html.to_ascii_lowercase().contains("<img") || !html_to_plain_text(html).trim().is_empty()
}

/// The signature a draft written from `from_email` on `account_id` opens
/// with, as the compose window picks it: the address's own, else the
/// account's reply default for a reply, else the account's default. Its id
/// and its HTML laid out for mail; `None` when the account has none.
pub(super) async fn default_signature(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    from_email: &str,
    is_reply: bool,
) -> Result<Option<(String, String)>, ToolError> {
    let signature = rtsk::db::queries_extra::db_resolve_signature_for_compose(
        &read_db(boot_state)?,
        account_id.to_string(),
        Some(from_email.to_string()),
        is_reply,
    )
    .await
    .map_err(ToolError::failed)?;
    Ok(signature
        .filter(|signature| shows_something(&signature.body_html))
        .map(|signature| (signature.id, mail_signature(&signature.body_html))))
}

/// The HTML a draft is stored with: what the assistant wrote, the signature
/// and the quoted original, apart so the compose window opens it as it
/// opens one of its own.
pub(super) fn draft_body(
    editor_html: &str,
    signature: Option<&str>,
    quote: Option<&str>,
) -> String {
    join_draft(editor_html, signature, quote)
}

/// The font and size the user writes mail in, from the settings the
/// compose toolbar writes.
async fn mail_font(boot_state: &Arc<BootSharedState>) -> Result<MailFont, ToolError> {
    let (family, size) = read(boot_state, |conn| {
        Ok((
            db::db::queries::get_setting(conn, "compose_font_family")?,
            db::db::queries::get_setting(conn, "compose_font_size")?,
        ))
    })
    .await?;
    Ok(MailFont::from_settings(family.as_deref(), size.as_deref()))
}

/// A saved draft made ready to send.
pub(super) struct OutgoingBody {
    pub html: String,
    pub text: String,
    /// The signature's images, staged under the send's staging directory.
    pub attachments: Vec<SendWireAttachment>,
}

/// The plain text sent beside the HTML, part by part as the compose window
/// writes it.
fn outgoing_text(sections: &DraftSections<'_>, signature: Option<&str>) -> String {
    let mut text = html_to_plain_text(sections.editor_html)
        .trim_end()
        .to_string();
    if let Some(signature) = signature {
        text.push_str("\n\n\n");
        text.push_str(html_to_plain_text(signature).trim_end());
    }
    if let Some(quote) = sections.quote {
        text.push_str("\n\n");
        text.push_str(&html_to_plain_text(quote));
    }
    text
}

/// The text of a stored draft, signature and quoted original included, as
/// its recipients would read it.
pub(crate) fn draft_text(stored_html: &str) -> String {
    let (_, html) = service_api::actions::DraftPreferences::split(stored_html);
    let sections = split_draft(html);
    let signature = sections
        .signature
        .filter(|signature| shows_something(signature));
    outgoing_text(&sections, signature)
}

/// Lay out the stored HTML of a draft as the Send button would, and stage
/// the images it moves into inline parts for `action.send` to take.
pub(super) async fn outgoing_body(
    boot_state: &Arc<BootSharedState>,
    send_id: &PlanId,
    stored_html: &str,
) -> Result<OutgoingBody, ToolError> {
    let font = mail_font(boot_state).await?;
    let sections = split_draft(stored_html);
    let signature = sections
        .signature
        .filter(|signature| shows_something(signature))
        .map(mail_signature);
    let text = outgoing_text(&sections, signature.as_deref());
    let html = outgoing_html(
        sections.editor_html,
        signature.as_deref(),
        font,
        sections.quote,
    );
    let mail_token = uuid::Uuid::new_v4().simple().to_string();
    let (html, images) = extract_data_images(&html, &mail_token);
    let html = pin_image_sizes(&html);
    if images.is_empty() {
        return Ok(OutgoingBody {
            html,
            text,
            attachments: Vec::new(),
        });
    }
    let staging = crate::send_vault::staging_dir(boot_state.app_data_dir(), send_id);
    let attachments = tokio::task::spawn_blocking(move || stage(&staging, images))
        .await
        .map_err(|error| ToolError::failed(format!("staging the signature images: {error}")))??;
    Ok(OutgoingBody {
        html,
        text,
        attachments,
    })
}

/// Write each image to `<index>.bin` in `staging`, through a temporary
/// file so `action.send` never reads half of one.
fn stage(
    staging: &Path,
    images: Vec<rte::mail_html::InlineImage>,
) -> Result<Vec<SendWireAttachment>, ToolError> {
    let failed = |path: &Path, error: std::io::Error| {
        ToolError::failed(format!("{}: {error}", path.display()))
    };
    std::fs::create_dir_all(staging).map_err(|error| failed(staging, error))?;
    images
        .into_iter()
        .enumerate()
        .map(|(index, image)| {
            let relative_path = format!("{index}.bin");
            let path: PathBuf = staging.join(&relative_path);
            let partial = staging.join(format!("{index}.bin.part"));
            std::fs::write(&partial, &image.data).map_err(|error| failed(&partial, error))?;
            std::fs::rename(&partial, &path).map_err(|error| failed(&path, error))?;
            Ok(SendWireAttachment {
                source: SendAttachmentSource::StagingFile {
                    relative_path,
                    content_hash: *blake3::hash(&image.data).as_bytes(),
                },
                size: image.data.len() as u64,
                mime: image.mime_type,
                filename: image.filename,
                content_id: Some(image.content_id),
                delivery: service_api::AttachmentDelivery::Attached,
                cloud_host: service_api::CloudAttachmentHost::Auto,
            })
        })
        .collect()
}

/// Remove what was staged for `send_id`, once `action.send` answered: it
/// moved what it accepted into its vault.
pub(super) async fn clear_staging(boot_state: &Arc<BootSharedState>, send_id: &PlanId) {
    let staging = crate::send_vault::staging_dir(boot_state.app_data_dir(), send_id);
    if let Err(error) = tokio::fs::remove_dir_all(&staging).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("could not remove {}: {error}", staging.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_of_spaces_shows_nothing_and_an_image_does() {
        assert!(!shows_something("<p> </p><p><br></p>"));
        assert!(shows_something("<p><IMG src=\"cid:logo@x\"></p>"));
        assert!(shows_something("<p>Ann</p>"));
    }

    #[test]
    fn the_text_part_follows_the_layout_of_the_html_part() {
        let stored = draft_body("<p>Hello</p>", Some("<p>Ann</p>"), Some("<p>Before</p>"));
        let sections = split_draft(&stored);
        let text = outgoing_text(&sections, sections.signature);
        assert!(text.starts_with("Hello\n\n\nAnn\n\n"));
        assert!(text.trim_end().ends_with("Before"));
    }

    #[test]
    fn staged_images_carry_the_hash_the_vault_checks() {
        let staging = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/agent-staging-test");
        let _ = std::fs::remove_dir_all(&staging);
        let image = rte::mail_html::InlineImage {
            content_id: "image001.x@courly".to_string(),
            filename: "image001.png".to_string(),
            mime_type: "image/png".to_string(),
            data: b"\x89PNG\r\n\x1a\nrest".to_vec(),
        };
        let staged = stage(&staging, vec![image.clone()]).expect("staged");
        assert_eq!(staged.len(), 1);
        assert_eq!(
            std::fs::read(staging.join("0.bin")).expect("read"),
            image.data
        );
        assert!(!staging.join("0.bin.part").exists());
        let SendAttachmentSource::StagingFile { content_hash, .. } = &staged[0].source;
        assert_eq!(content_hash, blake3::hash(&image.data).as_bytes());
        assert_eq!(staged[0].content_id.as_deref(), Some("image001.x@courly"));
        let _ = std::fs::remove_dir_all(&staging);
    }
}
