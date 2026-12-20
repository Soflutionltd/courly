//! Personal Outlook contacts from the selected resident account.
use super::engine::{call, check_data_dir};
use service_api::RequestParams;

pub struct MailboxContact {
    pub name: String,
    pub email: String,
}

/// A missing grant returns contacts_reconnect_required. Never open sign-in
/// automatically: offer the user the choice to connect this mailbox.
pub fn mailbox_contacts(
    data_dir: String,
    account_id: String,
    query: String,
) -> Result<Vec<MailboxContact>, String> {
    check_data_dir(&data_dir)?;
    if account_id.trim().is_empty() || query.len() > 4096 {
        return Err("contacts_invalid_request".into());
    }
    let contacts: Vec<(String, String)> =
        call(RequestParams::MailboxContacts { account_id, query }).map_err(|error| {
            ["contacts_reconnect_required", "contacts_unsupported"]
                .into_iter()
                .find(|code| error.ends_with(code))
                .unwrap_or("contacts_unavailable")
                .to_owned()
        })?;
    Ok(contacts
        .into_iter()
        .map(|(name, email)| MailboxContact { name, email })
        .collect())
}

/// Use the desktop address index without sending keystrokes to a provider.
pub fn recipient_suggestions(
    account_id: String,
    data_dir: String,
    query: String,
) -> Result<Vec<MailboxContact>, String> {
    let prefix = query.trim().to_lowercase();
    if prefix.is_empty() || prefix.len() > 320 {
        return Ok(Vec::new());
    }
    let path = std::path::Path::new(&data_dir).join(db::db::DB_FILE_NAME);
    let conn = super::thread::open_read_only(&path)?;
    let expression = db::db::sql_fragments::build_fts_query(&prefix);
    if expression.is_empty() {
        return Ok(Vec::new());
    }
    // Filter before ranking so another mailbox cannot crowd out local matches.
    let mut statement = conn.prepare(
        "SELECT email, display_name, 0 AS priority, frequency AS weight FROM contacts
         WHERE (account_id = ?1 OR (account_id IS NULL AND source = 'user'))
           AND rowid IN (SELECT rowid FROM contacts_fts WHERE contacts_fts MATCH ?2)
         UNION ALL
         SELECT email, display_name, 1, times_sent_to + times_sent_cc FROM seen_addresses
         WHERE account_id = ?1 AND rowid IN
           (SELECT rowid FROM seen_addresses_fts WHERE seen_addresses_fts MATCH ?2)
         UNION ALL
         SELECT email, display_name, 2, 0 FROM gal_cache
         WHERE account_id = ?1 AND (instr(lower(email), ?3) = 1 OR instr(' ' || lower(display_name), ' ' || ?3) > 0)
         ORDER BY priority, weight DESC, email LIMIT 40"
    ).map_err(|error| error.to_string())?;
    let matches = statement
        .query_map(rusqlite::params![account_id, expression, prefix], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(|error| error.to_string())?;
    let mut addresses = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in matches {
        let (address, display_name) = entry.map_err(|error| error.to_string())?;
        let email = address.trim();
        if !email.contains('@')
            || email.contains(['<', '>', ',', ';'])
            || email.contains(char::is_whitespace)
            || email.contains(char::is_control)
        {
            continue;
        }
        let name = display_name.unwrap_or_default();
        let lower_name = name.to_lowercase();
        let lower_email = email.to_lowercase();
        if lower_email.starts_with(&prefix)
            || lower_name.starts_with(&prefix)
            || lower_name
                .split_whitespace()
                .any(|word| word.starts_with(&prefix))
        {
            if !seen.insert(lower_email) {
                continue;
            }
            addresses.push(MailboxContact {
                name,
                email: email.to_owned(),
            });
        }
    }
    addresses.sort_by_key(|contact| !contact.email.to_lowercase().starts_with(&prefix));
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggests_seen_addresses_by_name_and_partial_address() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        super::super::database::open_courly_database(path.clone()).unwrap();
        let conn = rusqlite::Connection::open(dir.path().join(db::db::DB_FILE_NAME)).unwrap();
        conn.execute_batch("INSERT INTO accounts (id,email) VALUES ('first','first@example.test'),('second','second@example.test');
            INSERT INTO seen_addresses(email, account_id, display_name, first_seen_at, last_seen_at)
            VALUES ('jp@example.org','first','Jean Petit',1,2),('jp@other.org','second','Jean Petit',1,2);
            INSERT INTO contacts(id,email,display_name,account_id) VALUES ('saved','jp@example.org','Jean Petit','first');").unwrap();
        for term in ["j", "JP@ex", "Petit"] {
            let hits = recipient_suggestions("first".into(), path.clone(), term.into()).unwrap();
            assert_eq!(hits.len(), 1, "{term}");
            assert_eq!(hits[0].email, "jp@example.org");
        }
        assert!(
            recipient_suggestions("first".into(), path, "jp@other".into())
                .unwrap()
                .is_empty()
        );
    }
}
