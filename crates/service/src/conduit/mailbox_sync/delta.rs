//! Mailbox-local template revisions. The subject contains only an opaque
//! id, generation and digest. A new generation is durable before retiring
//! older ones. A deletion keeps a small head so offline clients cannot
//! resurrect it. No device-local account id is sent to another computer.
use super::*;

pub(super) const SEED: &str = "@legacy";
const DELETED: &str = "deleted";

trait Store {
    async fn get(&self, key: &str) -> Result<String, String>;
    async fn get_many(&self, keys: Vec<String>) -> Result<BTreeMap<String, String>, String>;
    async fn put(&self, key: String, body: Option<String>) -> Result<(), String>;
}

impl Store for SyncContext<'_> {
    async fn get_many(&self, keys: Vec<String>) -> Result<BTreeMap<String, String>, String> {
        self.engine
            .app_data_get_many(self.account, keys)
            .await
            .map_err(|e| e.to_string())
    }
    async fn get(&self, key: &str) -> Result<String, String> {
        self.engine
            .app_data_get(self.account, key.to_owned())
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Template changed during sync".to_owned())
    }
    async fn put(&self, key: String, body: Option<String>) -> Result<(), String> {
        self.engine
            .app_data_set(self.account, key, body)
            .await
            .map_err(|e| e.to_string())
    }
}

fn valid_id(id: &str) -> bool {
    (1..=96).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Revision {
    generation: u64,
    hash: String,
    key: String,
}

impl Revision {
    fn parse(prefix: &str, key: &str) -> Option<(String, Self)> {
        let (id, suffix) = key.strip_prefix(prefix)?.split_once('.')?;
        let (number, hash) = suffix.split_once('.')?;
        let generation = number.parse::<u64>().ok()?;
        if !valid_id(id)
            || generation == 0
            || (hash != DELETED
                && (hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit())))
        {
            return None;
        }
        Some((
            id.into(),
            Self {
                generation,
                hash: hash.into(),
                key: key.into(),
            },
        ))
    }

    async fn load(&self, store: &impl Store, id: &str) -> Result<TemplateEntry, String> {
        self.decode(id, &store.get(&self.key).await?)
    }

    fn decode(&self, id: &str, body: &str) -> Result<TemplateEntry, String> {
        let mut doc = decode_document::<TemplateEntry>(body)?;
        if doc.entries.len() == 1
            && let Some(entry) = doc.entries.pop()
            && entry.id == id
            && entry.content_hash() == self.hash
        {
            return Ok(entry);
        }
        Err("Invalid template revision".into())
    }
}

fn row(entry: &TemplateEntry, scope: Option<&str>, synced_hash: Option<String>) -> SyncTemplateRow {
    SyncTemplateRow {
        id: entry.id.clone(),
        account_id: scope.map(str::to_owned),
        name: entry.name.clone(),
        subject: entry.subject.clone(),
        body_html: entry.body_html.clone(),
        synced_hash,
    }
}

async fn publish(
    store: &impl Store,
    prefix: &str,
    id: &str,
    generation: u64,
    entry: Option<&TemplateEntry>,
) -> Result<(), String> {
    let next = generation
        .checked_add(1)
        .ok_or("Template revision overflow")?;
    let (hash, body) = if let Some(entry) = entry {
        (
            entry.content_hash(),
            encode_document(&DocumentEnvelope {
                version: DOCUMENT_VERSION,
                entries: vec![entry],
            })?,
        )
    } else {
        (DELETED.to_owned(), String::new())
    };
    store
        .put(format!("{prefix}{id}.{next}.{hash}"), Some(body))
        .await
}

// All clients derive the same copy id, including after interrupted writes.
fn copy_id(hash: &str) -> String {
    hash_bytes(&[b"template conflict", hash.as_bytes()])
}

async fn preserve(
    store: &impl Store,
    prefix: &str,
    mut entry: TemplateEntry,
) -> Result<(), String> {
    entry.id = copy_id(&entry.content_hash());
    entry.name.push_str(" (2)");
    publish(store, prefix, &entry.id, 0, Some(&entry)).await
}

async fn reconcile(
    store: &impl Store,
    scope: Option<&str>,
    index: &BTreeMap<String, String>,
    local: &[LocalItem<TemplateEntry>],
    tombstones: &[String],
    state: &HashMap<String, String>,
) -> Result<SyncTemplateWrite, String> {
    let (prefix, legacy) = if scope.is_some() {
        ("tpl2.m.", KEY_TEMPLATES)
    } else {
        ("tpl2.p.", KEY_GLOBAL_TEMPLATES)
    };
    let mut write = SyncTemplateWrite::default();
    let mut heads: BTreeMap<String, Vec<Revision>> = BTreeMap::new();
    for key in index.keys() {
        if let Some((id, rev)) = Revision::parse(prefix, key) {
            heads.entry(id).or_default().push(rev);
        }
    }

    // Treat the v1 aggregate as a read-only seed. Never upload it again.
    // Individual heads, including deletions, always supersede its entries.
    let mut old = HashMap::new();
    if let Some(version) = index.get(legacy)
        && Some(version) != state.get(SEED)
    {
        let doc = decode_document::<TemplateEntry>(&store.get(legacy).await?)?;
        for entry in doc.entries {
            if valid_id(&entry.id) && !heads.contains_key(&entry.id) {
                old.insert(entry.id.clone(), entry);
            }
        }
        write.marked.push((SEED.into(), version.clone()));
    }
    let here: HashMap<_, _> = local
        .iter()
        .map(|item| (item.entry.id.as_str(), item))
        .collect();
    let removed: HashSet<_> = tombstones.iter().map(String::as_str).collect();
    let ids: std::collections::BTreeSet<_> = heads
        .keys()
        .chain(old.keys())
        .map(String::as_str)
        .chain(here.keys().copied())
        .chain(removed.iter().copied())
        .collect();
    let mut copies = HashSet::new();
    let mut downloads = Vec::new();
    for id in ids {
        if !valid_id(id) {
            return Err("Invalid template identifier".into());
        }
        let revisions = heads.get(id).map_or(&[][..], Vec::as_slice);
        let head = revisions.iter().max();
        let generation = head.map_or(0, |h| h.generation);
        let legacy_hash = old.get(id).map(SyncEntry::content_hash);
        let remote = head.map(|h| h.hash.as_str()).or(legacy_hash.as_deref());
        let item = here.get(id).copied();
        let base = item.and_then(|m| m.synced_hash.as_deref());
        let current = item.map(|m| m.entry.content_hash());
        // Equal generations are simultaneous writers. Save the losing edit
        // once before removing duplicate heads, even on a third workstation.
        let mut retire = Vec::new();
        for other in revisions.iter().filter(|r| Some(*r) != head) {
            if other.generation == generation
                && other.hash != DELETED
                && Some(other.hash.as_str()) != remote
                && !heads.contains_key(&copy_id(&other.hash))
                && copies.insert(other.hash.clone())
            {
                preserve(store, prefix, other.load(store, id).await?).await?;
            }
            retire.push(other);
        }
        if removed.contains(id) && item.is_none() {
            if remote != Some(DELETED) && (remote.is_some() || index.contains_key(legacy)) {
                if let Some(hash) = remote
                    && state.get(id).is_some_and(|base| base != hash)
                    && !heads.contains_key(&copy_id(hash))
                    && copies.insert(hash.to_owned())
                {
                    let entry = match head {
                        Some(revision) => revision.load(store, id).await?,
                        None => old.get(id).cloned().ok_or("Missing legacy template")?,
                    };
                    preserve(store, prefix, entry).await?;
                }
                publish(store, prefix, id, generation, None).await?;
                retire.extend(head);
            }
            write.cleared_tombstones.push(id.into());
        } else if let Some(item) = item
            && (remote == base || remote.is_none())
        {
            if current.as_deref() != base || (remote.is_none() && !index.contains_key(legacy)) {
                publish(store, prefix, id, generation, Some(&item.entry)).await?;
                retire.extend(head);
                write.marked.push((id.into(), item.entry.content_hash()));
            }
        } else if current.as_deref() == remote {
            if let Some(hash) = current
                && base != Some(hash.as_str())
            {
                write.marked.push((id.into(), hash));
            }
        } else if let Some(hash) = remote {
            if let (Some(item), Some(local_hash)) = (item, current)
                && base != Some(local_hash.as_str())
                && !heads.contains_key(&copy_id(&local_hash))
                && copies.insert(local_hash)
            {
                preserve(store, prefix, item.entry.clone()).await?;
            }
            if hash == DELETED {
                if item.is_some() {
                    write.deleted.push(id.into());
                }
            } else if let Some(revision) = head {
                downloads.push((id, revision));
            } else {
                let entry = old.get(id).ok_or("Missing legacy template")?;
                write.pulled.push(row(entry, scope, Some(hash.into())));
            }
        }
        // Only retire exact immutable keys observed before writing. Failures
        // are retried by the next index walk.
        for obsolete in retire {
            if let Err(e) = store.put(obsolete.key.clone(), None).await {
                log::warn!("Template cleanup deferred: {e}");
            }
        }
    }
    for batch in downloads.chunks(8) {
        let bodies = store
            .get_many(batch.iter().map(|(_, rev)| rev.key.clone()).collect())
            .await?;
        for (id, rev) in batch {
            let body = bodies.get(&rev.key).ok_or("Template changed during sync")?;
            write
                .pulled
                .push(row(&rev.decode(id, body)?, scope, Some(rev.hash.clone())));
        }
    }
    Ok(write)
}

pub(super) async fn sync(
    ctx: &SyncContext<'_>,
    scope: Option<&str>,
    index: &BTreeMap<String, String>,
    snapshot: &(Vec<LocalItem<TemplateEntry>>, Vec<String>),
    state: &HashMap<String, String>,
) -> Result<bool, String> {
    let (local, tombstones) = snapshot;
    let mut write = reconcile(ctx, scope, index, local, tombstones, state).await?;
    if write.is_empty() {
        return Ok(false);
    }
    let changed = !write.pulled.is_empty() || !write.deleted.is_empty();
    write.expected = local
        .iter()
        .map(|item| row(&item.entry, scope, item.synced_hash.clone()))
        .collect();
    write.expected_deletions = tombstones.clone();
    write.expected_deletions.sort();
    let owned = scope.map(str::to_owned);
    ctx.write_db
        .with_write(move |conn| {
            apply_template_sync_sync(
                conn,
                owned.as_deref(),
                &write,
                jiff::Timestamp::now().as_second(),
            )
        })
        .await?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Mailbox {
        data: RefCell<BTreeMap<String, String>>,
        gets: Cell<usize>,
        writes: Cell<usize>,
    }
    impl Store for Mailbox {
        async fn get_many(&self, keys: Vec<String>) -> Result<BTreeMap<String, String>, String> {
            let mut out = BTreeMap::new();
            for key in keys {
                out.insert(key.clone(), self.get(&key).await?);
            }
            Ok(out)
        }
        async fn get(&self, key: &str) -> Result<String, String> {
            self.gets.set(self.gets.get() + 1);
            self.data.borrow().get(key).cloned().ok_or("missing".into())
        }
        async fn put(&self, key: String, value: Option<String>) -> Result<(), String> {
            if let Some(value) = value {
                self.writes.set(self.writes.get() + 1);
                self.data.borrow_mut().insert(key, value);
            } else {
                self.data.borrow_mut().remove(&key);
            }
            Ok(())
        }
    }
    impl Mailbox {
        fn index(&self) -> BTreeMap<String, String> {
            self.data
                .borrow()
                .keys()
                .map(|k| (k.clone(), "v1".into()))
                .collect()
        }
        async fn pass(
            &self,
            device: &str,
            items: &[LocalItem<TemplateEntry>],
        ) -> SyncTemplateWrite {
            self.gets.set(0);
            self.writes.set(0);
            reconcile(
                self,
                Some(device),
                &self.index(),
                items,
                &[],
                &HashMap::new(),
            )
            .await
            .expect("sync")
        }
    }
    fn item(id: &str, title: &str, old: Option<&str>) -> LocalItem<TemplateEntry> {
        let entry = |name: &str| TemplateEntry {
            id: id.into(),
            name: name.into(),
            subject: None,
            body_html: "<p>Hello</p>".into(),
        };
        LocalItem {
            entry: entry(title),
            synced_hash: old.map(|name| entry(name).content_hash()),
        }
    }

    #[tokio::test]
    async fn two_devices_only_transfer_changed_bodies_and_bar_is_separate() {
        let bookings = Mailbox::default();
        let bar = Mailbox::default();
        let initial = [item("a", "Welcome", None), item("b", "Checkout", None)];
        bookings.pass("first", &initial).await;
        assert_eq!(bookings.writes.get(), 2);
        let b = bookings.pass("second", &[]).await;
        assert_eq!(b.pulled.len(), 2);
        assert!(
            b.pulled
                .iter()
                .all(|m| m.account_id.as_deref() == Some("second"))
        );
        assert!(bar.pass("bar", &[]).await.is_empty());
        let unchanged = [
            item("a", "Welcome", Some("Welcome")),
            item("b", "Checkout", Some("Checkout")),
        ];
        assert!(bookings.pass("first", &unchanged).await.is_empty());
        assert_eq!((bookings.gets.get(), bookings.writes.get()), (0, 0));
        let updated = [
            item("a", "New", Some("Welcome")),
            item("b", "Checkout", Some("Checkout")),
        ];
        bookings.pass("first", &updated).await;
        assert_eq!((bookings.gets.get(), bookings.writes.get()), (0, 1));
        assert_eq!(bookings.data.borrow().len(), 2);
        let changes = bookings.pass("second", &unchanged).await;
        assert_eq!((bookings.gets.get(), bookings.writes.get()), (1, 0));
        assert_eq!(changes.pulled.len(), 1);
        assert_eq!(changes.pulled[0].name, "New");
        assert!(bar.index().is_empty());
    }

    #[tokio::test]
    async fn import_legacy_once_then_propagate_deletion_without_resurrection() {
        let mailbox = Mailbox::default();
        let initial = item("a", "Old", Some("Old"));
        let doc = DocumentEnvelope {
            version: DOCUMENT_VERSION,
            entries: vec![initial.entry.clone()],
        };
        mailbox
            .data
            .borrow_mut()
            .insert(KEY_TEMPLATES.into(), encode_document(&doc).expect("encode"));
        let first = mailbox.pass("first", &[]).await;
        assert_eq!(first.pulled.len(), 1);
        let state = first.marked.into_iter().collect();
        let index = mailbox.index();
        let stable = reconcile(
            &mailbox,
            Some("first"),
            &index,
            std::slice::from_ref(&initial),
            &[],
            &state,
        )
        .await
        .expect("stable");
        assert!(stable.is_empty());
        assert_eq!((mailbox.gets.get(), mailbox.writes.get()), (1, 0));
        let removed = reconcile(&mailbox, Some("first"), &index, &[], &["a".into()], &state)
            .await
            .expect("delete");
        assert_eq!(removed.cleared_tombstones, ["a"]);
        assert_eq!(mailbox.pass("second", &[initial]).await.deleted, ["a"]);
        assert!(mailbox.pass("third", &[]).await.pulled.is_empty());
    }

    #[tokio::test]
    async fn concurrent_generations_converge_and_preserve_both_versions() {
        let mailbox = Mailbox::default();
        let index = mailbox.index();
        for name in ["Alice", "Bob"] {
            reconcile(
                &mailbox,
                Some(name),
                &index,
                &[item("a", name, None)],
                &[],
                &HashMap::new(),
            )
            .await
            .expect("write");
        }
        mailbox.pass("observer", &[]).await;
        let entries = mailbox.pass("other", &[]).await.pulled;
        assert_eq!(entries.len(), 2);
        for name in ["Alice", "Bob"] {
            assert!(entries.iter().any(|e| e.name.starts_with(name)));
        }
    }

    #[tokio::test]
    async fn offline_edit_or_delete_preserves_the_other_writers_changes() {
        for delete in [false, true] {
            let mailbox = Mailbox::default();
            mailbox.pass("first", &[item("a", "Remote", None)]).await;
            let offline = item("a", "Local", Some("Base"));
            let state =
                HashMap::from([("a".into(), offline.synced_hash.clone().expect("baseline"))]);
            if delete {
                reconcile(
                    &mailbox,
                    Some("second"),
                    &mailbox.index(),
                    &[],
                    &["a".into()],
                    &state,
                )
                .await
                .expect("delete");
            } else {
                mailbox.pass("second", &[offline]).await;
            }
            let entries = mailbox.pass("third", &[]).await.pulled;
            assert!(entries.iter().any(|e| e.name.starts_with("Remote")));
            assert_eq!(entries.iter().any(|e| e.name.starts_with("Local")), !delete);
        }
    }
}
