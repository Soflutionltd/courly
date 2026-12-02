//! Which optional parts of the folder column are shown, kept in the
//! `sidebar_hidden` setting: whole sections, and single smart folders and
//! labels the reader hid from their right-click menu.
//!
//! The setting lists what is hidden, so a part added later shows by default
//! for everyone who never touched the setting.

/// A part of the folder column the reader can take out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarSection {
    FavoriteContacts,
    /// The row listing starred mail, among the folders.
    StarredMail,
    SmartFolders,
    Labels,
}

impl SidebarSection {
    pub const ALL: [Self; 4] = [
        Self::FavoriteContacts,
        Self::StarredMail,
        Self::SmartFolders,
        Self::Labels,
    ];

    /// The word standing for the part in the setting.
    fn key(self) -> &'static str {
        match self {
            Self::FavoriteContacts => "contacts",
            Self::StarredMail => "starred",
            Self::SmartFolders => "smart",
            Self::Labels => "labels",
        }
    }
}

/// One smart folder or label the reader took out of the folder column,
/// by its id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HiddenItem {
    SmartFolder(String),
    Label(String),
}

impl HiddenItem {
    const SMART_FOLDER: &'static str = "smart-folder:";
    const LABEL: &'static str = "label:";

    /// The entry standing for the item in the setting.
    fn key(&self) -> String {
        match self {
            Self::SmartFolder(id) => format!("{}{id}", Self::SMART_FOLDER),
            Self::Label(id) => format!("{}{id}", Self::LABEL),
        }
    }

    fn parse(entry: &str) -> Option<Self> {
        if let Some(id) = entry.strip_prefix(Self::SMART_FOLDER) {
            return (!id.is_empty()).then(|| Self::SmartFolder(id.to_owned()));
        }
        entry
            .strip_prefix(Self::LABEL)
            .filter(|id| !id.is_empty())
            .map(|id| Self::Label(id.to_owned()))
    }
}

/// The parts taken out of the folder column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenSections {
    sections: Vec<SidebarSection>,
    items: Vec<HiddenItem>,
}

impl Default for HiddenSections {
    /// Before the reader chooses: favourite people are listed at the top of
    /// the column, so the row of starred mail, the other "favourites", is
    /// the one left out.
    fn default() -> Self {
        Self {
            sections: vec![SidebarSection::StarredMail],
            items: Vec::new(),
        }
    }
}

impl HiddenSections {
    /// Read the setting: nothing stored is the default, an empty value is
    /// "everything shown". Unknown words are ignored.
    pub fn parse(stored: Option<&str>) -> Self {
        let Some(stored) = stored else {
            return Self::default();
        };
        let entries = || stored.split(',').map(str::trim);
        Self {
            sections: SidebarSection::ALL
                .into_iter()
                .filter(|section| entries().any(|key| key == section.key()))
                .collect(),
            items: entries().filter_map(HiddenItem::parse).collect(),
        }
    }

    pub fn to_setting(&self) -> String {
        self.sections
            .iter()
            .map(|section| section.key().to_owned())
            .chain(self.items.iter().map(HiddenItem::key))
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn shows(&self, section: SidebarSection) -> bool {
        !self.sections.contains(&section)
    }

    pub fn set_shown(&mut self, section: SidebarSection, shown: bool) {
        self.sections.retain(|hidden| *hidden != section);
        if !shown {
            self.sections.push(section);
        }
    }

    /// Whether the smart folder or label `item` is listed in its section.
    pub fn shows_item(&self, item: &HiddenItem) -> bool {
        !self.items.contains(item)
    }

    pub fn set_item_shown(&mut self, item: &HiddenItem, shown: bool) {
        self.items.retain(|hidden| hidden != item);
        if !shown {
            self.items.push(item.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_stored_hides_starred_mail_only() {
        let hidden = HiddenSections::parse(None);
        assert!(!hidden.shows(SidebarSection::StarredMail));
        assert!(hidden.shows(SidebarSection::FavoriteContacts));
        assert!(hidden.shows(SidebarSection::SmartFolders));
        assert!(hidden.shows(SidebarSection::Labels));
    }

    #[test]
    fn an_empty_setting_shows_everything() {
        let hidden = HiddenSections::parse(Some(""));
        assert!(
            SidebarSection::ALL
                .into_iter()
                .all(|section| hidden.shows(section))
        );
    }

    #[test]
    fn a_choice_survives_being_stored() {
        let mut hidden = HiddenSections::default();
        hidden.set_shown(SidebarSection::StarredMail, true);
        hidden.set_shown(SidebarSection::SmartFolders, false);
        hidden.set_shown(SidebarSection::Labels, false);
        hidden.set_shown(SidebarSection::Labels, false);
        let stored = hidden.to_setting();
        assert_eq!(stored, "smart,labels");
        assert_eq!(HiddenSections::parse(Some(&stored)), hidden);
        assert_eq!(
            HiddenSections::parse(Some("smart, nonsense")),
            HiddenSections {
                sections: vec![SidebarSection::SmartFolders],
                items: Vec::new(),
            }
        );
    }

    #[test]
    fn single_smart_folders_and_labels_are_hidden_and_shown_again() {
        let mut hidden = HiddenSections::parse(Some("starred"));
        let smart = HiddenItem::SmartFolder("unread-today".into());
        let label = HiddenItem::Label("12".into());
        hidden.set_item_shown(&smart, false);
        hidden.set_item_shown(&label, false);
        let stored = hidden.to_setting();
        assert_eq!(stored, "starred,smart-folder:unread-today,label:12");
        let read = HiddenSections::parse(Some(&stored));
        assert!(!read.shows_item(&smart));
        assert!(!read.shows_item(&label));
        assert!(!read.shows(SidebarSection::StarredMail));

        hidden.set_item_shown(&label, true);
        assert!(hidden.shows_item(&label));
        assert_eq!(hidden.to_setting(), "starred,smart-folder:unread-today");
    }
}
