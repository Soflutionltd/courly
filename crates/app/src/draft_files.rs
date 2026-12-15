//! Local draft files use the same content checks as session restore, in a
//! separate directory so pruning a closed session cannot empty a saved draft.
use std::path::{Path, PathBuf};

use crate::pop_out::{compose::ComposeAttachment, session};

fn directory(base: &Path, id: &str) -> PathBuf {
    base.join("draft-files")
        .join(blake3::hash(id.as_bytes()).to_hex().as_str())
}

type File = (session::AttachmentEntry, service_api::CloudAttachmentHost);

pub(crate) fn keep(
    base: &Path,
    id: &str,
    files: &[ComposeAttachment],
) -> Result<Option<String>, String> {
    if files.is_empty() {
        return Ok(None);
    }
    let entries = session::store_attachments(&directory(base, id), files);
    if entries.len() != files.len() {
        return Err("could not save draft attachments".to_string());
    }
    let manifest: Vec<File> = entries
        .into_iter()
        .zip(files.iter().map(|f| f.cloud_host.clone()))
        .collect();
    serde_json::to_string(&manifest)
        .map(Some)
        .map_err(|e| e.to_string())
}

pub(crate) fn restore(base: &Path, id: &str, data: &str) -> (Vec<ComposeAttachment>, bool) {
    let Ok(manifest) = serde_json::from_str::<Vec<File>>(data) else {
        // Older failed submissions recorded filenames but not their bytes.
        return (Vec::new(), true);
    };
    let dir = directory(base, id);
    let count = manifest.len();
    let mut files = Vec::with_capacity(count);
    for (entry, host) in manifest {
        if let Some(mut file) = session::load_attachments(&dir, &[entry]).pop() {
            file.cloud_host = host;
            files.push(file);
        }
    }
    let missing = files.len() != count;
    (files, missing)
}

pub(crate) fn forget(base: &Path, id: &str) {
    if let Err(e) = std::fs::remove_dir_all(directory(base, id))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("Failed to clean up draft files: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pop_out::compose::AttachmentData;

    #[test]
    fn changing_attachments_alone_marks_the_draft_for_saving() {
        use crate::pop_out::compose::{ComposeMessage, ComposeState, update_compose};
        let mut state = ComposeState::new(&[]);
        update_compose(
            &mut state,
            ComposeMessage::FilesSelected {
                files: vec![invitation()],
                rejected: None,
            },
        );
        assert!(state.draft_dirty);
        state.draft_dirty = false;
        update_compose(&mut state, ComposeMessage::RemoveAttachment(0));
        assert!(state.draft_dirty);
    }

    fn invitation() -> ComposeAttachment {
        ComposeAttachment {
            name: "Invitation.localvault".into(),
            mime_type: "application/octet-stream".into(),
            data: AttachmentData::Memory(std::sync::Arc::new(b"test".to_vec())),
            delivery: service_api::AttachmentDelivery::Attached,
            cloud_host: service_api::CloudAttachmentHost::Auto,
        }
    }

    #[test]
    fn closing_a_session_does_not_drop_the_saved_invitation() {
        let temp = tempfile::tempdir().expect("profile");
        let manifest = keep(temp.path(), "a", &[invitation()])
            .expect("write")
            .expect("manifest");
        session::prune_attachments(temp.path(), &std::collections::HashSet::new());
        let (files, missing) = restore(temp.path(), "a", &manifest);
        assert!(!missing);
        assert_eq!(files[0].name, "Invitation.localvault");
        assert_eq!(files[0].data.as_bytes(), Some(b"test".as_slice()));
        assert!(restore(temp.path(), "b", &manifest).1);
        let mut partial: Vec<File> = serde_json::from_str(&manifest).expect("entries");
        let mut missing = partial[0].clone();
        missing.0.file = blake3::hash(b"lost").to_hex().to_string();
        partial.insert(0, missing);
        let (kept, lost) = restore(
            temp.path(),
            "a",
            &serde_json::to_string(&partial).expect("updated manifest"),
        );
        assert!(lost);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].name, "Invitation.localvault");
        forget(temp.path(), "a");
        assert!(restore(temp.path(), "a", &manifest).1);
    }
}
