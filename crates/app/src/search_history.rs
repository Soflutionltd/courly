//! The searches the reader ran, offered again when the search field is
//! clicked while empty. Kept in the `search_history` setting as a JSON list,
//! most recent first, and only while Settings keeps search history on.

/// How many searches are kept.
const MAX_ENTRIES: usize = 15;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchHistory(Vec<String>);

impl SearchHistory {
    pub fn parse(saved: Option<&str>) -> Self {
        let Some(saved) = saved else {
            return Self::default();
        };
        match serde_json::from_str::<Vec<String>>(saved) {
            Ok(entries) => Self(entries.into_iter().take(MAX_ENTRIES).collect()),
            Err(e) => {
                log::warn!("search_history: unreadable saved list, starting empty: {e}");
                Self::default()
            }
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.0).unwrap_or_else(|e| {
            log::error!("search_history: could not serialise the list: {e}");
            "[]".to_owned()
        })
    }

    pub fn entries(&self) -> &[String] {
        &self.0
    }

    /// Put a search at the top, once: the same words in another case or
    /// spacing take the place of the older one. Returns whether the list
    /// changed.
    pub fn record(&mut self, query: &str) -> bool {
        let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
        if query.is_empty() {
            return false;
        }
        if self.0.first() == Some(&query) {
            return false;
        }
        let key = query.to_lowercase();
        self.0.retain(|entry| entry.to_lowercase() != key);
        self.0.insert(0, query);
        self.0.truncate(MAX_ENTRIES);
        true
    }

    /// Take one search out. Returns whether it was there.
    pub fn remove(&mut self, query: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|entry| entry != query);
        self.0.len() != before
    }

    /// Returns whether there was anything to clear.
    pub fn clear(&mut self) -> bool {
        let had_any = !self.0.is_empty();
        self.0.clear();
        had_any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_goes_on_top_once_whatever_its_case_or_spacing() {
        let mut history = SearchHistory::default();
        assert!(history.record("facture"));
        assert!(history.record("Nathalie"));
        assert!(history.record("  FACTURE  "));
        assert_eq!(history.entries(), ["FACTURE", "Nathalie"]);
        assert!(!history.record("FACTURE"));
        assert!(!history.record("   "));
    }

    #[test]
    fn the_list_keeps_the_most_recent_ones() {
        let mut history = SearchHistory::default();
        for number in 0..MAX_ENTRIES + 3 {
            history.record(&format!("q{number}"));
        }
        assert_eq!(history.entries().len(), MAX_ENTRIES);
        assert_eq!(history.entries()[0], format!("q{}", MAX_ENTRIES + 2));
    }

    #[test]
    fn removing_and_clearing_and_the_saved_form() {
        let mut history = SearchHistory::default();
        history.record("a");
        history.record("b");
        assert_eq!(SearchHistory::parse(Some(&history.to_json())), history);
        assert!(history.remove("a"));
        assert!(!history.remove("a"));
        assert!(history.clear());
        assert!(!history.clear());
        assert_eq!(
            SearchHistory::parse(Some("not json")),
            SearchHistory::default()
        );
        assert_eq!(SearchHistory::parse(None), SearchHistory::default());
    }
}
