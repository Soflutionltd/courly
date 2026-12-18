//! Upgrade pre-encryption account passwords before any provider can open.
//! Scan on each boot so restored profiles also go through the same gate.
use common::crypto::{decrypt_value, encrypt_value, is_encrypted};
use rusqlite::{Connection, TransactionBehavior, params};
use zeroize::Zeroizing;

pub(super) fn migrate(conn: &mut Connection, key: &[u8; 32]) -> Result<(), String> {
    let sqlite_error = |_: rusqlite::Error| "password migration storage error".to_owned();
    conn.pragma_update(None, "secure_delete", true)
        .map_err(sqlite_error)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let mut changed = false;
    for column in [
        "imap_password",
        "smtp_password",
        "caldav_password",
        "caldav_username",
    ] {
        // Only fixed column names enter SQL. Never interpolate credentials or IDs.
        let rows = tx
            .prepare(&format!(
                "SELECT id, {column} FROM accounts WHERE {column} IS NOT NULL"
            ))
            .map_err(sqlite_error)?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    Zeroizing::new(row.get::<_, String>(1)?),
                ))
            })
            .map_err(sqlite_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_error)?;
        for (id, value) in rows {
            if is_encrypted(&value) {
                // A failed authentication is not evidence of plaintext.
                let _verified = Zeroizing::new(decrypt_value(key, &value)?);
                continue;
            }
            let sealed = encrypt_value(key, &value)?;
            let stored: String = tx
                .query_row(
                    &format!("UPDATE accounts SET {column} = ?1 WHERE id = ?2 RETURNING {column}"),
                    params![sealed, id],
                    |row| row.get(0),
                )
                .map_err(sqlite_error)?;
            if Zeroizing::new(decrypt_value(key, &stored)?) != value {
                return Err("password verification failed".into());
            }
            changed = true;
        }
    }
    tx.commit().map_err(sqlite_error)?;
    if changed {
        let busy: i32 = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
            .map_err(sqlite_error)?;
        if busy != 0 {
            log::warn!("Password migration committed; WAL checkpoint busy");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: [u8; 32] = [41; 32];
    fn profile() -> Connection {
        let conn = Connection::open_in_memory().expect("test credential");
        conn.execute_batch("CREATE TABLE accounts(id TEXT PRIMARY KEY, imap_password TEXT, smtp_password TEXT, caldav_password TEXT, caldav_username TEXT);").expect("test credential");
        conn
    }

    #[test]
    fn mixed_credentials_keep_original_bytes_across_restarts() {
        let mut conn = profile();
        let original = encrypt_value(&KEY, "outgoing").expect("test credential");
        conn.execute(
            "INSERT INTO accounts VALUES ('a',?1,?2,?3,'calendar-user'), ('b',NULL,?4,NULL,NULL)",
            params![" incoming ", original, "col:on\u{e9}", "second"],
        )
        .expect("test credential");
        migrate(&mut conn, &KEY).expect("test credential");
        let read = |conn: &Connection| {
            conn.query_row("SELECT a.imap_password, a.smtp_password, a.caldav_password, b.smtp_password, b.caldav_password FROM accounts a, accounts b WHERE a.id='a' AND b.id='b'",[], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,Option<String>>(4)?))).expect("test credential")
        };
        let username: String = conn
            .query_row(
                "SELECT caldav_username FROM accounts WHERE id='a'",
                [],
                |row| row.get(0),
            )
            .expect("calendar account");
        assert_eq!(
            decrypt_value(&KEY, &username).expect("username"),
            "calendar-user"
        );
        let first = read(&conn);
        assert_eq!(
            decrypt_value(&KEY, &first.0).expect("test credential"),
            " incoming "
        );
        assert_eq!(first.1, original);
        assert_eq!(
            decrypt_value(&KEY, &first.2).expect("test credential"),
            "col:on\u{e9}"
        );
        assert_eq!(
            decrypt_value(&KEY, &first.3).expect("test credential"),
            "second"
        );
        assert!(first.4.is_none());
        migrate(&mut conn, &KEY).expect("test credential");
        assert_eq!(read(&conn), first);
    }

    #[test]
    fn foreign_ciphertext_aborts_the_whole_transaction() {
        let mut conn = profile();
        let foreign = encrypt_value(&[5; 32], "other").expect("test credential");
        conn.execute(
            "INSERT INTO accounts VALUES ('a','before',NULL,?1,NULL)",
            [&foreign],
        )
        .expect("test credential");
        assert!(migrate(&mut conn, &KEY).is_err());
        let unchanged: bool = conn
            .query_row(
                "SELECT imap_password='before' AND caldav_password=?1 FROM accounts",
                [foreign],
                |r| r.get(0),
            )
            .expect("test credential");
        assert!(unchanged);
    }
}
