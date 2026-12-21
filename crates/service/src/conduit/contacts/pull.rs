use std::collections::HashSet;

use conduit_sync::{Error, SyncEngine};
use conduit_types::{AccountId, AddressBookId, ContactCard, ContactCorpus, ProtocolKind};
use db::db::WriteTxn;
use db::db::queries_extra::{
    delete_seen_address_google_other, reconcile_contact_claims_sync,
    release_unclaimed_contact_sync, upsert_contact_claim_sync, upsert_contact_sync,
    upsert_seen_address_google_other,
};
use service_state::WriteDbState;

use super::map::{ContactProjection, contact_write_rows};
use crate::conduit::ConduitProviderKind;

#[derive(Debug, Clone, Copy)]
pub struct ContactPullPolicy {
    pub source: &'static str,
    pub projection: ContactProjection,
}

pub fn policy_for_protocol(protocol: ProtocolKind) -> Option<ContactPullPolicy> {
    match protocol {
        ProtocolKind::Jmap => Some(ContactPullPolicy {
            source: "jmap",
            projection: ContactProjection::PackSecondEmail,
        }),
        ProtocolKind::Graph => Some(ContactPullPolicy {
            source: "graph",
            projection: ContactProjection::FanOutPerEmail,
        }),
        ProtocolKind::Gmail => Some(ContactPullPolicy {
            source: "google",
            projection: ContactProjection::PackSecondEmail,
        }),
        ProtocolKind::CardDav => Some(ContactPullPolicy {
            source: "carddav",
            projection: ContactProjection::PackSecondEmail,
        }),
        _ => None,
    }
}

#[must_use]
pub fn should_pull_on_cycle(provider: ConduitProviderKind, cycle: u32) -> bool {
    let divisor = match provider {
        ConduitProviderKind::Jmap => 1,
        ConduitProviderKind::Graph | ConduitProviderKind::Imap => 5,
        ConduitProviderKind::Gmail => 20,
    };
    cycle.is_multiple_of(divisor)
}

/// Pull the full account contact snapshot and reconcile remote claims atomically.
pub async fn run_contact_pull(
    engine: &SyncEngine,
    account_id: &str,
    provider: ConduitProviderKind,
    write_db: &WriteDbState,
) -> Result<usize, String> {
    let account = AccountId(account_id.to_string());
    let address_books = match engine.address_books_list(&account).await {
        Ok(address_books) => address_books,
        Err(error) if is_unsupported(&error) => return Ok(0),
        Err(error) => return Err(format!("contact address books: {}", detail(&error))),
    };
    // Native providers use the account-wide route. CardDAV multiget hydration
    // is address-book scoped, so its contact provenance selects the per-book
    // path before any pull. The unsupported fallback keeps the contract sound
    // for future scoped-only providers without fanning Google out over groups.
    let carddav_books = address_books
        .iter()
        .filter(|book| book.provenance.provider == ProtocolKind::CardDav)
        .collect::<Vec<_>>();
    let (mut cards, mut failed_ids) = if !carddav_books.is_empty() {
        let mut cards = Vec::new();
        let mut failed_ids = HashSet::new();
        for address_book in carddav_books {
            let (book_cards, book_failed_ids) =
                collect_contact_pages(engine, &account, Some(address_book.id.clone()))
                    .await
                    .map_err(|error| format!("CardDAV address-book pull: {}", detail(&error)))?;
            cards.extend(book_cards);
            failed_ids.extend(book_failed_ids);
        }
        (cards, failed_ids)
    } else {
        match collect_contact_pages(engine, &account, None).await {
            Ok(snapshot) => snapshot,
            Err(error) if is_unsupported(&error) => {
                let mut cards = Vec::new();
                let mut failed_ids = HashSet::new();
                for address_book in &address_books {
                    let (book_cards, book_failed_ids) =
                        collect_contact_pages(engine, &account, Some(address_book.id.clone()))
                            .await
                            .map_err(|error| {
                                format!("contact address-book pull: {}", detail(&error))
                            })?;
                    cards.extend(book_cards);
                    failed_ids.extend(book_failed_ids);
                }
                (cards, failed_ids)
            }
            Err(error) => return Err(format!("contact pull: {}", detail(&error))),
        }
    };
    // Google exposes its auto-collected People corpus as a distinct synthetic
    // address book. It is deliberately the sole per-book pull after the
    // account-wide snapshot: regular Google groups would each re-download the
    // main corpus, while this book is a separate endpoint and must land in
    // `seen_addresses` rather than `contacts`.
    for address_book in address_books
        .iter()
        .filter(|book| book.corpus == ContactCorpus::OtherAutoCollected)
    {
        let (other_cards, other_failed_ids) =
            collect_contact_pages(engine, &account, Some(address_book.id.clone()))
                .await
                .map_err(|error| format!("other contacts pull: {}", detail(&error)))?;
        cards.extend(other_cards);
        failed_ids.extend(other_failed_ids);
    }
    let account_id = account_id.to_string();
    let source_candidates: Vec<&'static str> = match provider {
        ConduitProviderKind::Jmap => vec!["jmap"],
        ConduitProviderKind::Graph => vec!["graph"],
        ConduitProviderKind::Gmail => vec!["google", "google_other"],
        ConduitProviderKind::Imap => vec!["carddav"],
    };
    write_db
        .with_write(move |conn| {
            let tx = conn
                .transaction()
                .map_err(|error| format!("begin contact pull: {error}"))?;
            let mut fetched_by_source: std::collections::HashMap<&str, HashSet<String>> =
                std::collections::HashMap::new();
            let mut count = 0;
            for card in cards {
                let Some(policy) = policy_for_protocol(card.provenance.provider) else {
                    continue;
                };
                if card.corpus == ContactCorpus::OtherAutoCollected {
                    for email in &card.emails {
                        let email = email.value.trim().to_lowercase();
                        if email.is_empty() {
                            continue;
                        }
                        upsert_seen_address_google_other(
                            &tx,
                            &email,
                            &account_id,
                            card.display_name.as_deref(),
                            jiff::Timestamp::now().as_second(),
                        )?;
                        upsert_contact_claim_sync(
                            &tx,
                            &account_id,
                            "google_other",
                            &card.native_id,
                            &email,
                            card.address_book_id.as_ref().map(|id| id.0.as_str()),
                            "other",
                        )?;
                        fetched_by_source
                            .entry("google_other")
                            .or_default()
                            .insert(card.native_id.clone());
                        count += 1;
                    }
                    continue;
                }
                let rows = contact_write_rows(&card, &account_id, policy.source, policy.projection);
                for row in rows {
                    upsert_contact_sync(&tx, &row)?;
                    upsert_contact_claim_sync(
                        &tx,
                        &account_id,
                        policy.source,
                        &card.native_id,
                        &row.email,
                        card.address_book_id.as_ref().map(|id| id.0.as_str()),
                        "main",
                    )?;
                    count += 1;
                }
                fetched_by_source
                    .entry(policy.source)
                    .or_default()
                    .insert(card.native_id);
            }
            for source in source_candidates {
                let fetched = fetched_by_source.remove(source).unwrap_or_default();
                reconcile_source(&tx, &account_id, source, &fetched, &failed_ids)?;
            }
            tx.commit()
                .map_err(|error| format!("commit contact pull: {error}"))?;
            Ok(count)
        })
        .await
}

/// The provider's own error: `Error::Account` displays only "account
/// operation failed".
pub(super) fn detail(error: &Error) -> String {
    match error {
        Error::Account(account_error) => match std::error::Error::source(account_error) {
            Some(cause) => format!("{account_error}: {cause}"),
            None => account_error.to_string(),
        },
        other => other.to_string(),
    }
}

fn is_unsupported(error: &Error) -> bool {
    matches!(
        error,
        Error::Account(account_error)
            if matches!(account_error.recovery(), conduit_types::RecoveryClass::Unsupported(_))
    )
}

/// Scoped to a resident slot. A detach drops the cache and a new sign-in
/// cannot inherit addresses from an earlier session.
#[derive(Default)]
pub(crate) struct MailboxContacts {
    fetched: Option<std::time::Instant>,
    addresses: Vec<(String, String)>,
}

impl MailboxContacts {
    pub(crate) async fn search(
        &mut self,
        engine: &SyncEngine,
        account_id: String,
        query: &str,
    ) -> Result<Vec<(String, String)>, String> {
        use conduit_types::{AccessErrorKind, AccountErrorKind, AuthErrorKind};
        if self
            .fetched
            .is_none_or(|time| time.elapsed().as_secs() >= 60)
        {
            let (cards, failed) = collect_graph_books(engine, &AccountId(account_id))
                .await
                .map_err(|error| match error {
                    Error::Account(error)
                        if matches!(
                            error.kind(),
                            AccountErrorKind::Authentication(
                                AuthErrorKind::Expired
                                    | AuthErrorKind::Revoked
                                    | AuthErrorKind::ReauthorizationRequired
                            ) | AccountErrorKind::Authorization(
                                AccessErrorKind::InsufficientScope
                                    | AccessErrorKind::PermissionDenied
                            )
                        ) =>
                    {
                        "contacts_reconnect_required"
                    }
                    _ => "contacts_unavailable",
                })?;
            if !failed.is_empty() {
                return Err("contacts_unavailable".into());
            }
            self.addresses = graph_addresses(cards);
            self.fetched = Some(std::time::Instant::now());
        }
        Ok(matching_addresses(&self.addresses, query))
    }
}

async fn collect_graph_books(
    engine: &SyncEngine,
    account: &AccountId,
) -> Result<(Vec<ContactCard>, HashSet<String>), Error> {
    let (mut cards, failed) = collect_contact_pages(engine, account, None).await?;
    let books = match engine.address_books_list(account).await {
        Ok(books) => books,
        Err(_) if !cards.is_empty() => {
            log::warn!("Microsoft contact folders unavailable, using default contacts");
            return Ok((cards, failed));
        }
        Err(error) => return Err(error),
    };
    for book in books
        .into_iter()
        .filter(|book| !book.is_default && book.provenance.provider == ProtocolKind::Graph)
    {
        match collect_contact_pages(engine, account, Some(book.id)).await {
            Ok((extra, missing)) => {
                if !missing.is_empty() {
                    log::warn!("Incomplete Microsoft contact folder");
                }
                cards.extend(extra);
            }
            Err(error) => {
                log::warn!("Microsoft contact folder unavailable");
                if cards.is_empty() {
                    return Err(error);
                }
            }
        }
    }
    Ok((cards, failed))
}

fn graph_addresses(cards: Vec<ContactCard>) -> Vec<(String, String)> {
    let mut addresses = std::collections::BTreeMap::new();
    for card in cards {
        if card.provenance.provider != ProtocolKind::Graph {
            continue;
        }
        let name = card.display_name.as_deref().unwrap_or_default().trim();
        for field in card.emails {
            let email = field.value.trim();
            let Some((local, domain)) = email.split_once('@') else {
                continue;
            };
            if local.is_empty()
                || domain.is_empty()
                || domain.contains('@')
                || email.contains(['<', '>', ',', ';'])
                || email.contains(char::is_whitespace)
                || email.contains(char::is_control)
            {
                continue;
            }
            let name = if name.is_empty() || name.contains(char::is_control) {
                email
            } else {
                name
            };
            addresses
                .entry(email.to_lowercase())
                .or_insert_with(|| (name.to_owned(), email.to_owned()));
        }
    }
    let mut addresses: Vec<_> = addresses.into_values().collect();
    addresses.sort_by_cached_key(|(name, _)| name.to_lowercase());
    addresses
}

fn matching_addresses(addresses: &[(String, String)], query: &str) -> Vec<(String, String)> {
    // The directory needs all rows. The phone caps its typeahead separately.
    if query.trim().is_empty() {
        return addresses.to_vec();
    }
    let query = query.trim().to_lowercase();
    let mut ranked = addresses
        .iter()
        .filter_map(|pair| {
            let name = pair.0.to_lowercase();
            let email = pair.1.to_lowercase();
            if email.starts_with(&query)
                || name
                    .split(|ch: char| !ch.is_alphanumeric())
                    .any(|part| part.starts_with(&query))
            {
                Some((0, pair))
            } else if name.contains(&query) || email.contains(&query) {
                Some((1, pair))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, pair)| pair.clone()).collect()
}

async fn collect_contact_pages(
    engine: &SyncEngine,
    account: &AccountId,
    address_book: Option<AddressBookId>,
) -> Result<(Vec<ContactCard>, HashSet<String>), Error> {
    let mut cursor = None;
    let mut cards = Vec::new();
    let mut failed_ids = HashSet::new();
    loop {
        let page = engine
            .contacts_list(account, address_book.clone(), cursor)
            .await?;
        failed_ids.extend(page.failed_ids);
        cards.extend(page.items);
        cursor = page.next_cursor;
        if cursor.is_none() {
            return Ok((cards, failed_ids));
        }
    }
}

/// Retire the claims a completed snapshot for `source` no longer contains and
/// prune the now-unclaimed local materialization (§ 5.3 snapshot reconcile).
///
/// The guard rules, all load-bearing:
/// - `failed_ids` are transient per-resource hydration failures, never treated
///   as deletions (they are excluded from the "absent -> retire" set inside
///   `reconcile_contact_claims_sync`), so a page that failed to hydrate the
///   whole prior snapshot prunes nothing, and a clean empty enumeration
///   (empty fetched, empty `failed_ids`) legitimately deletes-all.
/// - The retire is source-scoped: a `"google"` pass only touches `"google"`
///   claims, never `"google_other"` (or another provider's) claims.
/// - A `contacts` row is deleted only when NO remaining claim (any source /
///   account) references its email, preserving cross-provider dedup; a locally
///   authored `source='user'` row is never pruned even when its email was also
///   claimed by a provider that has now dropped it.
/// - The `google_other` corpus prunes `seen_addresses`, not `contacts`.
fn reconcile_source(
    tx: &WriteTxn<'_>,
    account_id: &str,
    source: &str,
    fetched: &HashSet<String>,
    failed_ids: &HashSet<String>,
) -> Result<(), String> {
    let orphaned = reconcile_contact_claims_sync(tx, account_id, source, fetched, failed_ids)?;
    for email in orphaned {
        if source == "google_other" {
            delete_seen_address_google_other(tx, &email, account_id)?;
        } else {
            // Never prune a locally authored contact: the upsert preserves
            // `source='user'` against provider writes, so the reconcile must
            // not delete one just because the provider that also claimed its
            // email dropped it. The Mac's address book keeps its own.
            release_unclaimed_contact_sync(tx, &email)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use db::db::WriteConn;
    use rusqlite::params;
    use service_state::WriteDbState;
    use tempfile::TempDir;

    const ACCOUNT: &str = "acct-1";

    #[test]
    fn mailbox_contacts_search_personal_graph_addresses_only() {
        let mut crowded = vec![("Other".to_string(), "otherjp@example.org".to_string()); 55];
        crowded.push(("Jean-Pierre".to_string(), "jp@example.org".to_string()));
        assert_eq!(matching_addresses(&crowded, "").len(), crowded.len());
        assert_eq!(matching_addresses(&crowded, "jp").len(), crowded.len());
        assert_eq!(matching_addresses(&crowded, "jp")[0].1, "jp@example.org");
        use conduit_types::{ContactEmail, ContactId, ContactProvenance};
        let card = ContactCard {
            id: ContactId("one".into()),
            address_book_id: None,
            native_id: "one".into(),
            etag: None,
            provenance: ContactProvenance {
                provider: ProtocolKind::Graph,
                native: "one".into(),
                address_book_native: None,
            },
            corpus: ContactCorpus::Main,
            display_name: Some(" Éva ".into()),
            emails: [
                "eva@example.test",
                "EVA@example.test",
                "other@example.test",
                "bad",
                "a@b,c@d",
            ]
            .into_iter()
            .map(|value| ContactEmail {
                value: value.into(),
                kind: None,
                is_primary: false,
            })
            .collect(),
            phones: vec![],
            organizations: vec![],
            addresses: vec![],
            notes: None,
            photo_url: None,
            photo: None,
        };
        let mut foreign = card.clone();
        foreign.provenance.provider = ProtocolKind::Jmap;
        foreign.emails[0].value = "foreign@example.test".into();
        let addresses = graph_addresses(vec![foreign, card]);
        assert_eq!(matching_addresses(&addresses, "").len(), 2);
        assert_eq!(matching_addresses(&addresses, "éVA").len(), 2);
        assert_eq!(
            matching_addresses(&addresses, " OTHER@ "),
            vec![("Éva".into(), "other@example.test".into())]
        );
        assert!(matching_addresses(&addresses, "%").is_empty());
    }

    fn fresh_db() -> (WriteDbState, TempDir) {
        let tmp = TempDir::new().expect("temp dir");
        let pool = db::db::open_writer_pool(tmp.path()).expect("writer pool");
        (WriteDbState::from_pool(pool), tmp)
    }

    fn seed_account(conn: &WriteConn<'_>, account_id: &str) {
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, email) VALUES (?1, ?2)",
            params![account_id, format!("{account_id}@example.test")],
        )
        .expect("seed account");
    }

    fn seed_contact(conn: &WriteConn<'_>, email: &str, source: &str) {
        conn.execute(
            "INSERT INTO contacts (id, email, source, account_id, server_id) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                format!("{source}-{ACCOUNT}-{email}"),
                email,
                source,
                ACCOUNT,
                format!("srv-{email}")
            ],
        )
        .expect("seed contact");
    }

    fn seed_seen_google_other(conn: &WriteConn<'_>, email: &str) {
        conn.execute(
            "INSERT INTO seen_addresses \
             (email, account_id, source, first_seen_at, last_seen_at) \
             VALUES (?1, ?2, 'google_other', 0, 0)",
            params![email, ACCOUNT],
        )
        .expect("seed seen address");
    }

    fn seed_claim(conn: &WriteConn<'_>, source: &str, server_id: &str, email: &str) {
        upsert_contact_claim_sync(conn, ACCOUNT, source, server_id, email, None, "main")
            .expect("seed claim");
    }

    fn contact_exists(conn: &WriteConn<'_>, email: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM contacts WHERE email = ?1",
            params![email],
            |row| row.get::<_, i64>(0),
        )
        .expect("count contacts")
            > 0
    }

    fn claim_exists(conn: &WriteConn<'_>, source: &str, server_id: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM contact_claims WHERE source = ?1 AND server_id = ?2",
            params![source, server_id],
            |row| row.get::<_, i64>(0),
        )
        .expect("count claims")
            > 0
    }

    fn seen_exists(conn: &WriteConn<'_>, email: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM seen_addresses WHERE email = ?1",
            params![email],
            |row| row.get::<_, i64>(0),
        )
        .expect("count seen")
            > 0
    }

    fn empty() -> HashSet<String> {
        HashSet::new()
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|id| (*id).to_string()).collect()
    }

    /// A `server_id` the provider tried but failed to hydrate is transient, not
    /// a remote delete: its claim survives and the materialized row stays, even
    /// when the fetched set is empty (the whole snapshot failed to hydrate).
    #[test]
    fn contact_pull_reconcile_excludes_failed_ids() {
        let (write_db, _tmp) = fresh_db();
        write_db
            .with_write_sync(|conn| {
                seed_account(conn, ACCOUNT);
                seed_contact(conn, "a@x.test", "google");
                seed_claim(conn, "google", "srv-A", "a@x.test");

                let tx = conn.transaction().map_err(|e| e.to_string())?;
                reconcile_source(&tx, ACCOUNT, "google", &empty(), &set(&["srv-A"]))?;
                tx.commit().map_err(|e| e.to_string())?;

                assert!(claim_exists(conn, "google", "srv-A"), "failed id retained");
                assert!(contact_exists(conn, "a@x.test"), "failed id not pruned");
                Ok(())
            })
            .expect("reconcile");
    }

    /// A clean empty enumeration (empty fetched AND empty `failed_ids`) is a
    /// real delete-all: the claim is retired and the now-unclaimed row deleted.
    #[test]
    fn contact_pull_reconcile_clean_empty_deletes_all() {
        let (write_db, _tmp) = fresh_db();
        write_db
            .with_write_sync(|conn| {
                seed_account(conn, ACCOUNT);
                seed_contact(conn, "a@x.test", "google");
                seed_claim(conn, "google", "srv-A", "a@x.test");

                let tx = conn.transaction().map_err(|e| e.to_string())?;
                reconcile_source(&tx, ACCOUNT, "google", &empty(), &empty())?;
                tx.commit().map_err(|e| e.to_string())?;

                assert!(!claim_exists(conn, "google", "srv-A"), "claim retired");
                assert!(!contact_exists(conn, "a@x.test"), "row deleted");
                Ok(())
            })
            .expect("reconcile");
    }

    /// A `"google"` prune is source-scoped: it never retires a `"google_other"`
    /// claim nor prunes its `seen_addresses` corpus.
    #[test]
    fn contact_pull_reconcile_is_source_scoped() {
        let (write_db, _tmp) = fresh_db();
        write_db
            .with_write_sync(|conn| {
                seed_account(conn, ACCOUNT);
                seed_contact(conn, "g@x.test", "google");
                seed_claim(conn, "google", "srv-G", "g@x.test");
                seed_seen_google_other(conn, "o@x.test");
                seed_claim(conn, "google_other", "srv-GO", "o@x.test");

                let tx = conn.transaction().map_err(|e| e.to_string())?;
                reconcile_source(&tx, ACCOUNT, "google", &empty(), &empty())?;
                tx.commit().map_err(|e| e.to_string())?;

                assert!(!contact_exists(conn, "g@x.test"), "google row pruned");
                assert!(
                    claim_exists(conn, "google_other", "srv-GO"),
                    "google_other claim untouched by a google prune"
                );
                assert!(
                    seen_exists(conn, "o@x.test"),
                    "google_other seen row untouched"
                );
                Ok(())
            })
            .expect("reconcile");
    }

    /// A locally authored `source='user'` row is never pruned, even when a
    /// provider that also claimed its email drops it.
    #[test]
    fn contact_pull_reconcile_preserves_user_authored_row() {
        let (write_db, _tmp) = fresh_db();
        write_db
            .with_write_sync(|conn| {
                seed_account(conn, ACCOUNT);
                seed_contact(conn, "shared@x.test", "user");
                seed_claim(conn, "google", "srv-S", "shared@x.test");

                let tx = conn.transaction().map_err(|e| e.to_string())?;
                reconcile_source(&tx, ACCOUNT, "google", &empty(), &empty())?;
                tx.commit().map_err(|e| e.to_string())?;

                assert!(!claim_exists(conn, "google", "srv-S"), "claim retired");
                assert!(
                    contact_exists(conn, "shared@x.test"),
                    "user-authored row preserved"
                );
                Ok(())
            })
            .expect("reconcile");
    }

    /// Cross-provider dedup guard: one `contacts` row claimed by two providers
    /// survives while ANY claim remains, and is deleted only when the last
    /// claim is retired.
    #[test]
    fn contact_pull_reconcile_keeps_cross_provider_claimed_row() {
        let (write_db, _tmp) = fresh_db();
        write_db
            .with_write_sync(|conn| {
                seed_account(conn, ACCOUNT);
                seed_contact(conn, "dup@x.test", "google");
                seed_claim(conn, "google", "srv-DG", "dup@x.test");
                seed_claim(conn, "graph", "srv-DR", "dup@x.test");

                // Google drops the contact; Graph still claims the email.
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                reconcile_source(&tx, ACCOUNT, "google", &empty(), &empty())?;
                tx.commit().map_err(|e| e.to_string())?;
                assert!(
                    !claim_exists(conn, "google", "srv-DG"),
                    "google claim retired"
                );
                assert!(claim_exists(conn, "graph", "srv-DR"), "graph claim remains");
                assert!(
                    contact_exists(conn, "dup@x.test"),
                    "row kept while Graph still claims it"
                );

                // Graph drops it too; now no claim references the email.
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                reconcile_source(&tx, ACCOUNT, "graph", &empty(), &empty())?;
                tx.commit().map_err(|e| e.to_string())?;
                assert!(
                    !claim_exists(conn, "graph", "srv-DR"),
                    "graph claim retired"
                );
                assert!(
                    !contact_exists(conn, "dup@x.test"),
                    "row deleted once the last claim is gone"
                );
                Ok(())
            })
            .expect("reconcile");
    }

    /// A provider dropping a person the Mac's address book still holds hands
    /// the row back to the address book instead of deleting it.
    #[test]
    fn contact_pull_reconcile_hands_device_held_row_back_to_the_address_book() {
        let (write_db, _tmp) = fresh_db();
        write_db
            .with_write_sync(|conn| {
                seed_account(conn, ACCOUNT);
                seed_contact(conn, "both@x.test", "graph");
                seed_claim(conn, "graph", "srv-B", "both@x.test");
                conn.execute(
                    "INSERT INTO device_contact_claims (server_id, email) \
                     VALUES ('mac-B', 'both@x.test')",
                    [],
                )
                .map_err(|e| e.to_string())?;

                let tx = conn.transaction().map_err(|e| e.to_string())?;
                reconcile_source(&tx, ACCOUNT, "graph", &empty(), &empty())?;
                tx.commit().map_err(|e| e.to_string())?;

                let (source, server_id): (String, Option<String>) = conn
                    .query_row(
                        "SELECT source, server_id FROM contacts WHERE email = 'both@x.test'",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .map_err(|e| e.to_string())?;
                assert_eq!(source, "macos");
                assert_eq!(server_id.as_deref(), Some("mac-B"));
                Ok(())
            })
            .expect("reconcile");
    }

    #[test]
    fn contact_pull_cadence_preserves_each_source_budget() {
        assert!(should_pull_on_cycle(ConduitProviderKind::Jmap, 0));
        assert!(should_pull_on_cycle(ConduitProviderKind::Jmap, 1));
        assert!(should_pull_on_cycle(ConduitProviderKind::Graph, 0));
        assert!(!should_pull_on_cycle(ConduitProviderKind::Graph, 4));
        assert!(should_pull_on_cycle(ConduitProviderKind::Graph, 5));
        assert!(should_pull_on_cycle(ConduitProviderKind::Imap, 5));
        assert!(should_pull_on_cycle(ConduitProviderKind::Gmail, 0));
        assert!(!should_pull_on_cycle(ConduitProviderKind::Gmail, 19));
        assert!(should_pull_on_cycle(ConduitProviderKind::Gmail, 20));
    }
}
