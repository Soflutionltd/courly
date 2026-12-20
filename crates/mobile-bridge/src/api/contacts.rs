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
