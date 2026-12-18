//! HTML signatures: importing one exported from Outlook or a browser. How a
//! signature and its images are laid out and sent is `rte::mail_html`,
//! shared with the Service.

use std::path::Path;

use base64::Engine as _;

pub use rte::mail_html::*;

/// Read a signature saved as `.htm` / `.html`. The body is kept, styles of
/// the head included, and images stored next to the file (Outlook writes
/// them to a `<name>_files` folder) are embedded so the signature no longer
/// depends on the file system.
pub fn import_signature_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let html = decode(&bytes);
    let body = crate::pop_out::compose::embeddable_body(&html);
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    Ok(embed_local_images(&body, base))
}

/// A signature pasted as HTML, ready to keep as an HTML signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedSignature {
    pub html: String,
    /// Images the paste referenced by `cid:` that no synced message holds.
    pub missing_images: usize,
}

/// Whether pasted HTML is a laid out signature to keep as it is, as opposed
/// to styled words the editor can insert directly at the caret.
pub fn is_laid_out(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    lower.contains("<img") || lower.contains("<table")
}

/// Turn HTML pasted from a mail client into a self-contained signature.
///
/// Outlook does not put a signature's images on the clipboard: the HTML
/// names them `cid:<id>`, the inline parts of the message it was copied
/// from. A signature copied from the user's own mail is in the mailbox many
/// times over, so each `cid:` is looked up among the synced inline
/// attachments and its bytes are embedded.
///
/// `source` is the `(account_id, message_id)` the HTML is the body of, when
/// it is known: that message's own parts are then preferred over another
/// message's part carrying the same content id.
pub async fn import_pasted_signature(
    db: std::sync::Arc<crate::db::Db>,
    inline_images: Option<rtsk::inline_image_store::InlineImageStoreReadState>,
    html: String,
    source: Option<(String, String)>,
) -> Result<PastedSignature, String> {
    let body = crate::pop_out::compose::embeddable_body(&html);
    let content_ids = cid_sources(&body);
    if content_ids.is_empty() {
        return Ok(PastedSignature {
            html: body,
            missing_images: 0,
        });
    }
    let lookup_ids = content_ids.clone();
    let candidates = db
        .with_read(move |conn| inline_image_hashes(conn, &lookup_ids, source.as_ref()))
        .await?;

    let mut found: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    if let Some(store) = inline_images.as_ref() {
        for (content_id, hashes) in content_ids.iter().zip(candidates) {
            for hash in hashes {
                if let Some((data, mime)) = store.get(hash).await? {
                    let encoded = base64::engine::general_purpose::STANDARD.encode(data);
                    found.insert(content_id.clone(), format!("data:{mime};base64,{encoded}"));
                    break;
                }
            }
        }
    }

    let missing_images = content_ids
        .iter()
        .filter(|content_id| !found.contains_key(*content_id))
        .count();
    let html = rewrite_img_sources(&body, |src| found.get(content_id_of(src)?).cloned());
    Ok(PastedSignature {
        html,
        missing_images,
    })
}

/// The distinct content ids the `<img>` tags reference, in document order.
fn cid_sources(html: &str) -> Vec<String> {
    let mut content_ids: Vec<String> = Vec::new();
    let _ = rewrite_img_sources(html, |src| {
        if let Some(content_id) = content_id_of(src)
            && !content_ids.iter().any(|known| known == content_id)
        {
            content_ids.push(content_id.to_string());
        }
        None
    });
    content_ids
}

/// For each content id, the hashes of the synced inline attachments carrying
/// it in this mailbox, the original message first, then newest first. Several are
/// returned because the image store may have dropped the bytes of some.
fn inline_image_hashes(
    conn: &rtsk::db::ReadConn<'_>,
    content_ids: &[String],
    source: Option<&(String, String)>,
) -> Result<Vec<Vec<String>>, String> {
    let mut statement = conn
        .prepare(
            "SELECT lower(hex(content_hash))
             FROM attachments
             WHERE content_id = ?1 AND account_id = ?2 AND content_hash IS NOT NULL
             GROUP BY content_hash
             ORDER BY max(account_id = ?2 AND message_id = ?3) DESC, max(rowid) DESC
             LIMIT 4",
        )
        .map_err(|e| format!("prepare signature image lookup: {e}"))?;
    let (account_id, message_id) = source.map_or(("", ""), |(account_id, message_id)| {
        (account_id.as_str(), message_id.as_str())
    });
    content_ids
        .iter()
        .map(|content_id| {
            let mut rows = statement
                .query([content_id.as_str(), account_id, message_id])
                .map_err(|e| format!("query signature image lookup: {e}"))?;
            let mut hashes = Vec::new();
            while let Some(row) = rows
                .next()
                .map_err(|e| format!("read signature image lookup: {e}"))?
            {
                hashes.push(
                    row.get::<_, String>(0)
                        .map_err(|e| format!("map signature image lookup: {e}"))?,
                );
            }
            Ok(hashes)
        })
        .collect()
}

/// Decode with the charset the file declares (Outlook on Windows writes
/// `windows-1252`), UTF-8 otherwise.
fn decode(bytes: &[u8]) -> String {
    if let Some((encoding, _)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding.decode(bytes).0.into_owned();
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    let declared = head.find("charset=").and_then(|start| {
        let rest = head[start + 8..].trim_start_matches(['"', '\'']);
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        encoding_rs::Encoding::for_label(&rest.as_bytes()[..end])
    });
    declared
        .unwrap_or(encoding_rs::UTF_8)
        .decode(bytes)
        .0
        .into_owned()
}

/// Replace `src` attributes pointing at local files with `data:` URIs.
/// Remote, `cid:` and `data:` sources, and files that cannot be read, are
/// left as they are.
///
/// Only an image stored under `base`, the folder of the signature file, is
/// embedded. A signature file comes from somewhere else, and its `src` is
/// its author's: an absolute path or one climbing out with `..` would put
/// any file of the user's, a private key for one, into the signature, and
/// from there into every mail sent.
fn embed_local_images(html: &str, base: &Path) -> String {
    let Ok(base) = base.canonicalize() else {
        return html.to_owned();
    };
    rewrite_img_sources(html, |src| {
        let lower = src.to_ascii_lowercase();
        if ["http:", "https:", "cid:", "data:"]
            .iter()
            .any(|scheme| lower.starts_with(scheme))
        {
            return None;
        }
        let relative = percent_decode(src.trim_start_matches("file://"));
        let path = base.join(relative).canonicalize().ok()?;
        if !path.starts_with(&base) {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        let mime = image_mime(&bytes)?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Some(format!("data:{mime};base64,{encoded}"))
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = value.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outlook_export_is_decoded_and_images_embedded() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/signature-import-test");
        let files = dir.join("Mon Atelier_files");
        std::fs::create_dir_all(&files).expect("dir");
        std::fs::write(files.join("image001.png"), PNG_START).expect("png");
        let html = b"<html><head><meta charset=windows-1252><style>p{margin:0}</style></head>\
            <body><p>Bient\xf4t</p><img src=\"Mon%20Atelier_files/image001.png\"></body></html>";
        let path = dir.join("Mon Atelier.htm");
        std::fs::write(&path, html).expect("htm");

        let imported = import_signature_file(&path).expect("import");
        assert!(imported.starts_with("<style>p{margin:0}</style><p>Bient\u{f4}t</p>"));
        assert!(imported.contains("src=\"data:image/png;base64,iVBORw0KGgo=\""));
    }

    /// The eight bytes every PNG file starts with.
    const PNG_START: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

    #[test]
    fn a_signature_file_embeds_nothing_from_outside_its_folder() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/signature-escape-test");
        let inside = dir.join("signature");
        std::fs::create_dir_all(&inside).expect("dir");
        // A real image, but next to the folder and not in it.
        std::fs::write(dir.join("outside.png"), PNG_START).expect("png");
        // A file in the folder that is no image.
        std::fs::write(inside.join("notes.png"), b"private notes").expect("notes");
        let outside = dir.join("outside.png");
        let html = format!(
            "<img src=\"../outside.png\"><img src=\"{}\"><img src=\"notes.png\">",
            outside.display()
        );
        assert_eq!(embed_local_images(&html, &inside), html);
    }

    #[test]
    fn remote_images_are_left_alone() {
        let html = "<img src=\"https://example.com/logo.png\" alt=\"x\">";
        assert_eq!(embed_local_images(html, Path::new("/nowhere")), html);
    }

    #[test]
    fn cid_sources_are_listed_once_in_order() {
        let html = "<img src=\"cid:logo@mail\"><IMG SRC='CID:badge@mail'>\
            <img src=\"cid:logo@mail\"><img src=\"https://example.com/a.png\">";
        assert_eq!(cid_sources(html), ["logo@mail", "badge@mail"]);
    }

    #[test]
    fn images_and_tables_make_a_laid_out_signature() {
        assert!(is_laid_out("<TABLE><tr><td>MonApp</td></tr></TABLE>"));
        assert!(is_laid_out("<p>MonApp <img src=\"cid:logo@mail\"></p>"));
        assert!(!is_laid_out("<p><b>MonApp</b> support</p>"));
    }
}
