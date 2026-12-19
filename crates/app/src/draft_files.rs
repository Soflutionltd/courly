//! Local draft files use the same content checks as session restore, in a
//! separate directory so pruning a closed session cannot empty a saved draft.
use std::path::{Path, PathBuf};

use crate::pop_out::{compose::ComposeAttachment, session};

fn directory(base: &Path, id: &str) -> PathBuf {
    base.join("draft-files")
        .join(blake3::hash(id.as_bytes()).to_hex().as_str())
}

// Keep only a marker under the hashed local draft id. No message content
// or address is included. Normal draft removal also clears this marker.
pub(crate) fn mark_submission(base: &Path, id: &str) -> std::io::Result<()> {
    let dir = directory(base, id);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("submission.pending"), [])
}

pub(crate) fn submission_pending(base: &Path, id: &str) -> bool {
    directory(base, id)
        .join("submission.pending")
        .try_exists()
        .unwrap_or(true)
}

pub(crate) fn clear_submission(base: &Path, id: &str) {
    if let Err(error) = std::fs::remove_file(directory(base, id).join("submission.pending"))
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("Failed to clear submission marker: {error}");
    }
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

/// A saved draft can outlive the session cache. Reuse only the same
/// draft's copy with the exact content hash recorded by the session.
pub(crate) fn resume_files(
    base: &Path,
    id: &str,
    entries: &[session::AttachmentEntry],
) -> Vec<ComposeAttachment> {
    let saved = directory(base, id);
    entries
        .iter()
        .filter_map(|entry| {
            let single = std::slice::from_ref(entry);
            session::load_attachments(base, single)
                .pop()
                .or_else(|| session::load_attachments(&saved, single).pop())
        })
        .collect()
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
    fn submission_survives_reopen_and_is_scoped_to_one_draft() {
        let root = tempfile::tempdir().expect("draft directory");
        let base = root.path();
        mark_submission(base, "draft-a").expect("submitted");
        assert!(submission_pending(base, "draft-a"));
        assert!(!submission_pending(base, "draft-b"));
        clear_submission(base, "draft-a");
        assert!(!submission_pending(base, "draft-a"));
        mark_submission(base, "draft-a").expect("retry");
        forget(base, "draft-a");
        assert!(!submission_pending(base, "draft-a"));
    }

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
    fn resume_recovers_only_matching_files_from_the_same_draft() {
        let profile = tempfile::tempdir().expect("profile");
        let base = profile.path();
        let entries = session::store_attachments(base, &[invitation()]);
        assert_eq!(entries.len(), 1);
        keep(base, "a", &[invitation()]).expect("save draft");
        session::prune_attachments(base, &std::collections::HashSet::new());
        assert!(session::load_attachments(base, &entries).is_empty());
        let files = resume_files(base, "a", &entries);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].data.as_bytes(), Some(b"test".as_slice()));
        assert!(resume_files(base, "b", &entries).is_empty());
        let mut other = entries;
        other[0].file = blake3::hash(b"different").to_hex().to_string();
        assert!(resume_files(base, "a", &other).is_empty());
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
