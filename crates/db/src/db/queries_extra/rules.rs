//! Mail rules (`filter_rules`): the list Settings edits, and the mail the
//! rules sweep runs them on. The rule documents themselves are read by
//! `sync::rules`; this module only stores and selects.

use rusqlite::{OptionalExtension as _, params};

use crate::db::{ReadConn, WriteConn};

/// One stored rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRule {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub is_enabled: bool,
    pub criteria_json: String,
    pub actions_json: String,
    pub sort_order: i64,
    /// Unix seconds.
    pub created_at: i64,
    pub hit_count: i64,
    /// Unix milliseconds of the last message the rule acted on.
    pub last_hit_at: Option<i64>,
}

const RULE_COLUMNS: &str = "id, account_id, name, COALESCE(is_enabled, 1), criteria_json,
     actions_json, COALESCE(sort_order, 0), COALESCE(created_at, 0), hit_count, last_hit_at";

fn rule_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredRule> {
    Ok(StoredRule {
        id: row.get(0)?,
        account_id: row.get(1)?,
        name: row.get(2)?,
        is_enabled: row.get::<_, i64>(3)? != 0,
        criteria_json: row.get(4)?,
        actions_json: row.get(5)?,
        sort_order: row.get(6)?,
        created_at: row.get(7)?,
        hit_count: row.get(8)?,
        last_hit_at: row.get(9)?,
    })
}

/// Every rule of every account, in the order they run.
pub fn list_rules(conn: &ReadConn<'_>) -> Result<Vec<StoredRule>, String> {
    let sql = format!(
        "SELECT {RULE_COLUMNS} FROM filter_rules
         ORDER BY account_id, COALESCE(sort_order, 0), created_at, id"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map([], rule_from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// The switched-on rules, in the order they run. Read on the writer so the
/// sweep sees a rule the moment it is saved.
pub fn enabled_rules(conn: &WriteConn<'_>) -> Result<Vec<StoredRule>, String> {
    let sql = format!(
        "SELECT {RULE_COLUMNS} FROM filter_rules WHERE COALESCE(is_enabled, 1) = 1
         ORDER BY account_id, COALESCE(sort_order, 0), created_at, id"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map([], rule_from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// One rule, enabled or not.
pub fn get_rule(conn: &WriteConn<'_>, rule_id: &str) -> Result<Option<StoredRule>, String> {
    let sql = format!("SELECT {RULE_COLUMNS} FROM filter_rules WHERE id = ?1");
    conn.query_row(&sql, params![rule_id], rule_from_row)
        .optional()
        .map_err(|e| e.to_string())
}

/// What Settings sends to create or change a rule.
#[derive(Debug, Clone)]
pub struct RuleWrite {
    /// `None` creates a rule, placed last in its account's list.
    pub id: Option<String>,
    pub account_id: String,
    pub name: String,
    pub is_enabled: bool,
    pub criteria_json: String,
    pub actions_json: String,
}

/// Create or replace a rule; returns its id. Changing a rule's account
/// moves it to the end of the new account's list.
pub fn save_rule(conn: &WriteConn<'_>, rule: &RuleWrite) -> Result<String, String> {
    let existing = match rule.id.as_deref() {
        Some(id) => get_rule(conn, id)?,
        None => None,
    };
    let next_order = |account_id: &str| -> Result<i64, String> {
        conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM filter_rules WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())
    };
    match existing {
        Some(current) => {
            let sort_order = if current.account_id == rule.account_id {
                current.sort_order
            } else {
                super::app_data_sync::record_sync_tombstone_if_synced(
                    conn,
                    &current.account_id,
                    super::app_data_sync::NS_FILTER_RULES,
                    &current.id,
                )?;
                next_order(&rule.account_id)?
            };
            conn.execute(
                "UPDATE filter_rules SET account_id = ?2, name = ?3, is_enabled = ?4,
                    criteria_json = ?5, actions_json = ?6, sort_order = ?7
                 WHERE id = ?1",
                params![
                    current.id,
                    rule.account_id,
                    rule.name,
                    rule.is_enabled,
                    rule.criteria_json,
                    rule.actions_json,
                    sort_order
                ],
            )
            .map_err(|e| format!("update rule: {e}"))?;
            Ok(current.id)
        }
        None => {
            let id = rule
                .id
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            conn.execute(
                "INSERT INTO filter_rules
                   (id, account_id, name, is_enabled, criteria_json, actions_json, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    rule.account_id,
                    rule.name,
                    rule.is_enabled,
                    rule.criteria_json,
                    rule.actions_json,
                    next_order(&rule.account_id)?
                ],
            )
            .map_err(|e| format!("insert rule: {e}"))?;
            Ok(id)
        }
    }
}

pub fn set_rule_enabled(conn: &WriteConn<'_>, rule_id: &str, enabled: bool) -> Result<(), String> {
    conn.execute(
        "UPDATE filter_rules SET is_enabled = ?2 WHERE id = ?1",
        params![rule_id, enabled],
    )
    .map_err(|e| format!("switch rule: {e}"))?;
    Ok(())
}

pub fn delete_rule(conn: &WriteConn<'_>, rule_id: &str) -> Result<(), String> {
    if let Some(existing) = get_rule(conn, rule_id)? {
        super::app_data_sync::record_sync_tombstone_if_synced(
            conn,
            &existing.account_id,
            super::app_data_sync::NS_FILTER_RULES,
            rule_id,
        )?;
    }
    conn.execute("DELETE FROM filter_rules WHERE id = ?1", params![rule_id])
        .map_err(|e| format!("delete rule: {e}"))?;
    Ok(())
}

/// Give the listed rules the order of the list. Ids of other accounts or
/// unknown ids are ignored.
pub fn reorder_rules(
    conn: &WriteConn<'_>,
    account_id: &str,
    rule_ids: &[String],
) -> Result<(), String> {
    for (position, rule_id) in (0_i64..).zip(rule_ids) {
        conn.execute(
            "UPDATE filter_rules SET sort_order = ?3 WHERE id = ?1 AND account_id = ?2",
            params![rule_id, account_id, position],
        )
        .map_err(|e| format!("reorder rules: {e}"))?;
    }
    Ok(())
}

/// Count what a rule did.
pub fn record_rule_hits(
    conn: &WriteConn<'_>,
    rule_id: &str,
    count: i64,
    at_ms: i64,
) -> Result<(), String> {
    conn.execute(
        "UPDATE filter_rules SET hit_count = hit_count + ?2, last_hit_at = ?3 WHERE id = ?1",
        params![rule_id, count, at_ms],
    )
    .map_err(|e| format!("record rule hits: {e}"))?;
    Ok(())
}

/// The facts of a message the rules look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleMessageRow {
    pub account_id: String,
    pub message_id: String,
    pub thread_id: String,
    pub date: i64,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
    pub to_addresses: Option<String>,
    pub cc_addresses: Option<String>,
    pub subject: Option<String>,
    pub raw_size: Option<i64>,
    pub is_mailing_list: bool,
    pub is_meeting_invite: bool,
    pub has_attachments: bool,
}

const MESSAGE_COLUMNS: &str = "m.account_id, m.id, m.thread_id, m.date, m.from_name,
     m.from_address, m.to_addresses, m.cc_addresses, m.subject, m.raw_size,
     COALESCE(m.list_unsubscribe, '') <> '', COALESCE(m.has_meeting_invite, 0) <> 0,
     EXISTS (SELECT 1 FROM attachments a
             WHERE a.account_id = m.account_id AND a.message_id = m.id
               AND COALESCE(a.is_inline, 0) = 0)";

fn message_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RuleMessageRow> {
    Ok(RuleMessageRow {
        account_id: row.get(0)?,
        message_id: row.get(1)?,
        thread_id: row.get(2)?,
        date: row.get(3)?,
        from_name: row.get(4)?,
        from_address: row.get(5)?,
        to_addresses: row.get(6)?,
        cc_addresses: row.get(7)?,
        subject: row.get(8)?,
        raw_size: row.get(9)?,
        is_mailing_list: row.get(10)?,
        is_meeting_invite: row.get(11)?,
        has_attachments: row.get(12)?,
    })
}

/// Inbox mail dated from `since_ms` on that the sweep has not run the rules
/// on yet, oldest first.
pub fn rule_candidates(
    conn: &WriteConn<'_>,
    since_ms: i64,
    limit: u32,
) -> Result<Vec<RuleMessageRow>, String> {
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS}
         FROM message_folders mf
         JOIN messages m ON m.account_id = mf.account_id AND m.id = mf.message_id
         WHERE mf.folder_id = 'INBOX' AND m.date >= ?1
           AND NOT EXISTS (
               SELECT 1 FROM rule_evaluations e
               WHERE e.account_id = m.account_id AND e.message_id = m.id
           )
         ORDER BY m.date
         LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(params![since_ms, limit], message_from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// The newest `limit` messages of one folder, for "run this rule now".
pub fn folder_messages_for_rules(
    conn: &WriteConn<'_>,
    account_id: &str,
    folder_id: &str,
    limit: u32,
) -> Result<Vec<RuleMessageRow>, String> {
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS}
         FROM message_folders mf
         JOIN messages m ON m.account_id = mf.account_id AND m.id = mf.message_id
         WHERE mf.account_id = ?1 AND mf.folder_id = ?2
         ORDER BY m.date DESC
         LIMIT ?3"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(params![account_id, folder_id, limit], message_from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Mark messages as seen by the arrival sweep.
pub fn record_rule_evaluations(
    conn: &WriteConn<'_>,
    seen: &[(String, String, i64)],
) -> Result<(), String> {
    let mut stmt = conn
        .prepare(
            "INSERT OR IGNORE INTO rule_evaluations (account_id, message_id, message_date)
             VALUES (?1, ?2, ?3)",
        )
        .map_err(|e| e.to_string())?;
    for (account_id, message_id, date) in seen {
        stmt.execute(params![account_id, message_id, date])
            .map_err(|e| format!("record rule evaluation: {e}"))?;
    }
    Ok(())
}

/// Forget evaluations of mail dated before `before_ms`: the sweep no
/// longer looks that far back.
pub fn prune_rule_evaluations(conn: &WriteConn<'_>, before_ms: i64) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM rule_evaluations WHERE message_date < ?1",
        params![before_ms],
    )
    .map_err(|e| format!("prune rule evaluations: {e}"))
}

/// Every account's own address, lower-cased.
pub fn account_addresses(conn: &WriteConn<'_>) -> Result<Vec<(String, String)>, String> {
    let mut stmt = conn
        .prepare("SELECT id, lower(trim(email)) FROM accounts")
        .map_err(|e| e.to_string())?;
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn seeded() -> Connection {
        let conn = Connection::open_in_memory().expect("open");
        crate::db::migrations::run_all(&conn).expect("migrate");
        conn.execute_batch(
            "INSERT INTO accounts (id, email, provider) VALUES ('a1', 'Me@Example.com', 'imap');
             INSERT INTO folders (account_id, id, name) VALUES ('a1', 'INBOX', 'Inbox');
             INSERT INTO threads (id, account_id, subject) VALUES ('t1', 'a1', 'Hello');
             INSERT INTO messages (id, account_id, thread_id, subject, date, list_unsubscribe)
               VALUES ('m1', 'a1', 't1', 'Hello', 1000, '<mailto:x@y>'),
                      ('m2', 'a1', 't1', 'Again', 2000, NULL);
             INSERT INTO message_folders (account_id, message_id, folder_id)
               VALUES ('a1', 'm1', 'INBOX'), ('a1', 'm2', 'INBOX');
             INSERT INTO attachments (id, message_id, account_id, filename, is_inline)
               VALUES ('x1', 'm2', 'a1', 'a.pdf', 0), ('x2', 'm1', 'a1', 'logo.png', 1);",
        )
        .expect("seed");
        conn
    }

    fn rule(id: Option<&str>, account: &str) -> RuleWrite {
        RuleWrite {
            id: id.map(str::to_string),
            account_id: account.into(),
            name: "Invoices".into(),
            is_enabled: true,
            criteria_json: "{}".into(),
            actions_json: "{}".into(),
        }
    }

    #[test]
    fn rules_are_appended_reordered_switched_and_deleted() {
        let conn = seeded();
        let write = WriteConn::from_raw(&conn);
        let first = save_rule(&write, &rule(None, "a1")).expect("first");
        let second = save_rule(&write, &rule(None, "a1")).expect("second");
        let read = ReadConn::from_raw(&conn);
        let ids: Vec<String> = list_rules(&read)
            .expect("test step")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [first.clone(), second.clone()]);

        reorder_rules(&write, "a1", &[second.clone(), first.clone()]).expect("test step");
        let ids: Vec<String> = list_rules(&read)
            .expect("test step")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [second.clone(), first.clone()]);

        set_rule_enabled(&write, &second, false).expect("test step");
        let enabled: Vec<String> = enabled_rules(&write)
            .expect("test step")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(enabled, std::slice::from_ref(&first));

        let mut renamed = rule(Some(&first), "a1");
        renamed.name = "Bills".into();
        assert_eq!(save_rule(&write, &renamed).expect("test step"), first);
        assert_eq!(
            get_rule(&write, &first)
                .expect("test step")
                .expect("test step")
                .name,
            "Bills"
        );

        record_rule_hits(&write, &first, 3, 99).expect("test step");
        let stored = get_rule(&write, &first)
            .expect("test step")
            .expect("test step");
        assert_eq!((stored.hit_count, stored.last_hit_at), (3, Some(99)));

        delete_rule(&write, &first).expect("test step");
        assert!(get_rule(&write, &first).expect("test step").is_none());
    }

    #[test]
    fn candidates_are_unseen_inbox_mail_from_the_window() {
        let conn = seeded();
        let write = WriteConn::from_raw(&conn);
        let all = rule_candidates(&write, 0, 10).expect("test step");
        assert_eq!(all.len(), 2);
        assert!(all[0].is_mailing_list && !all[0].has_attachments);
        assert!(!all[1].is_mailing_list && all[1].has_attachments);

        assert_eq!(
            rule_candidates(&write, 1500, 10).expect("test step").len(),
            1
        );

        record_rule_evaluations(&write, &[("a1".into(), "m1".into(), 1000)]).expect("test step");
        let left: Vec<String> = rule_candidates(&write, 0, 10)
            .expect("test step")
            .into_iter()
            .map(|m| m.message_id)
            .collect();
        assert_eq!(left, ["m2"]);

        assert_eq!(prune_rule_evaluations(&write, 1500).expect("test step"), 1);
        assert_eq!(rule_candidates(&write, 0, 10).expect("test step").len(), 2);
    }

    #[test]
    fn a_folder_lists_its_newest_messages_and_accounts_their_address() {
        let conn = seeded();
        let write = WriteConn::from_raw(&conn);
        let newest = folder_messages_for_rules(&write, "a1", "INBOX", 1).expect("test step");
        assert_eq!(newest[0].message_id, "m2");
        assert_eq!(
            account_addresses(&write).expect("test step"),
            [("a1".to_string(), "me@example.com".to_string())]
        );
    }
}
