//! What the reader put in favourites, kept in the `favorite_contacts`
//! setting and listed in the folder column in the order it was added:
//! people, a click showing the mail that person sent, and folders and
//! labels, a click opening them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteContact {
    pub address: String,
    /// The name shown for the person; their address when none is known.
    pub name: String,
}

/// A folder of the column. A folder that no longer exists is not shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteFolder {
    /// The account the folder is in; `None` for a row of All Accounts
    /// (Inbox, Sent...), which covers every account.
    pub account_id: Option<String>,
    pub folder_id: String,
}

/// A label of the column, shared by every account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteLabel {
    pub label_id: String,
}

/// One favourite. Saved untagged, so the lists saved before folders could
/// be favourites, people only, read unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Favorite {
    Contact(FavoriteContact),
    Folder(FavoriteFolder),
    Label(FavoriteLabel),
}

/// The favourites, in the order they were added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Favorites(Vec<Favorite>);

impl Favorites {
    /// Read the saved setting. An unreadable value starts an empty list
    /// rather than failing the boot.
    pub fn parse(json: Option<&str>) -> Self {
        let Some(json) = json else {
            return Self::default();
        };
        serde_json::from_str(json).map(Self).unwrap_or_else(|e| {
            log::warn!("favorite_contacts: unreadable saved list, starting empty: {e}");
            Self::default()
        })
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.0).unwrap_or_else(|e| {
            log::error!("favorite_contacts: could not serialise the list: {e}");
            "[]".to_owned()
        })
    }

    pub fn entries(&self) -> &[Favorite] {
        &self.0
    }

    /// The favourite person with this address, whatever its letter case.
    pub fn get(&self, address: &str) -> Option<&FavoriteContact> {
        self.0.iter().find_map(|favorite| match favorite {
            Favorite::Contact(contact) if contact.address.eq_ignore_ascii_case(address) => {
                Some(contact)
            }
            _ => None,
        })
    }

    /// Star the person, or unstar them when they already are a favourite.
    pub fn toggle(&mut self, address: &str, name: &str) {
        let before = self.0.len();
        self.0.retain(|favorite| {
            !matches!(favorite, Favorite::Contact(contact)
                if contact.address.eq_ignore_ascii_case(address))
        });
        if self.0.len() == before {
            self.0.push(Favorite::Contact(FavoriteContact {
                address: address.to_owned(),
                name: name.to_owned(),
            }));
        }
    }

    /// Add a folder or a label, or take it out when it already is a
    /// favourite. A person goes through `toggle`, which matches the address
    /// whatever its case.
    pub fn toggle_place(&mut self, place: Favorite) {
        let before = self.0.len();
        self.0.retain(|kept| *kept != place);
        if self.0.len() == before {
            self.0.push(place);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(account: Option<&str>, id: &str) -> Favorite {
        Favorite::Folder(FavoriteFolder {
            account_id: account.map(str::to_owned),
            folder_id: id.to_owned(),
        })
    }

    #[test]
    fn starring_twice_removes_the_person_whatever_the_letter_case() {
        let mut favorites = Favorites::default();
        favorites.toggle("ann@example.com", "Ann Example");
        assert!(favorites.get("Ann@Example.com").is_some());
        favorites.toggle("ANN@example.com", "Ann Example");
        assert!(favorites.entries().is_empty());
    }

    #[test]
    fn the_list_survives_a_save_and_a_bad_value_starts_empty() {
        let mut favorites = Favorites::default();
        favorites.toggle("ann@example.com", "Ann Example");
        favorites.toggle_place(folder(Some("acc"), "f1"));
        favorites.toggle("bob@example.com", "bob@example.com");
        favorites.toggle_place(folder(None, "INBOX"));
        favorites.toggle_place(Favorite::Label(FavoriteLabel {
            label_id: "7".to_owned(),
        }));
        let saved = Favorites::parse(Some(&favorites.to_json()));
        assert_eq!(saved, favorites);
        assert!(matches!(saved.entries()[4], Favorite::Label(_)));
        assert_eq!(Favorites::parse(Some("not json")), Favorites::default());
        assert_eq!(Favorites::parse(None), Favorites::default());
    }

    #[test]
    fn a_list_saved_before_folders_reads_unchanged() {
        let saved = r#"[{"address":"ann@example.com","name":"Ann"}]"#;
        let favorites = Favorites::parse(Some(saved));
        assert_eq!(
            favorites.get("ann@example.com").map(|c| c.name.as_str()),
            Some("Ann")
        );
    }

    #[test]
    fn folders_and_people_keep_the_order_they_were_added_in() {
        let mut favorites = Favorites::default();
        favorites.toggle_place(folder(Some("acc"), "f1"));
        favorites.toggle("ann@example.com", "Ann");
        favorites.toggle_place(folder(Some("other"), "f1"));
        assert_eq!(favorites.entries().len(), 3);
        assert!(matches!(favorites.entries()[1], Favorite::Contact(_)));
        // The same folder of another account is another favourite; the
        // same one again takes it out.
        favorites.toggle_place(folder(Some("acc"), "f1"));
        assert_eq!(favorites.entries().len(), 2);
        assert!(favorites.get("ann@example.com").is_some());
    }
}
