use crate::db;
use crate::ui::token_input::{self, TokenInputValue};

use super::types::AccountInfo;

/// Guess a MIME type from a file name (uses the `mime_guess` crate's
/// database of 800+ extension mappings, falling back to
/// `application/octet-stream` for unknown extensions).
pub fn mime_from_extension(name: &str) -> String {
    mime_guess::from_path(name)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string()
}

/// Parse a comma-separated address string into a `TokenInputValue`.
pub(super) fn csv_to_token_input(csv: Option<&str>) -> TokenInputValue {
    let mut tiv = TokenInputValue::new();
    let Some(s) = csv else { return tiv };
    let mut seen = std::collections::HashSet::new();
    for addr in s.split(',') {
        let addr = addr.trim();
        if addr.is_empty() || !seen.insert(addr.to_ascii_lowercase()) {
            continue;
        }
        let id = token_input::TokenId(tiv.next_id);
        tiv.next_id += 1;
        tiv.tokens.push(token_input::Token {
            id,
            email: addr.to_string(),
            label: addr.to_string(),
            is_group: false,
            group_id: None,
            group_members: Vec::new(),
            member_count: None,
        });
    }
    tiv
}

pub(super) fn accounts_to_info(accounts: &[db::Account]) -> Vec<AccountInfo> {
    accounts
        .iter()
        .map(|a| AccountInfo {
            id: a.id.clone(),
            email: a.email.clone(),
            display_name: a.display_name.clone(),
            account_name: a.account_name.clone(),
            provider: a.provider.clone(),
        })
        .collect()
}

#[cfg(test)]
mod draft_recipient_tests {
    #[test]
    fn reopened_draft_shows_each_address_once_in_original_order() {
        let field =
            super::csv_to_token_input(Some("alice@example.com, ALICE@example.com,bob@example.com"));
        assert_eq!(field.tokens.len(), 2);
        assert_eq!(field.tokens[0].email, "alice@example.com");
        assert_eq!(field.tokens[1].email, "bob@example.com");
    }
}
