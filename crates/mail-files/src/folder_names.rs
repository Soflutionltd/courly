//! What a folder is for, told by its name in the languages mail programs
//! name their own folders in.

use crate::Role;

const NAMES: [(Role, &[&str]); 6] = [
    (
        Role::Inbox,
        &[
            "inbox",
            "bo\u{ee}te de r\u{e9}ception",
            "courrier entrant",
            "posteingang",
            "bandeja de entrada",
            "posta in arrivo",
            "caixa de entrada",
            "a receber",
            "postvak in",
            "innboks",
            "inkorgen",
            "indbakke",
            "skrzynka odbiorcza",
        ],
    ),
    (
        Role::Sent,
        &[
            "sent",
            "sent items",
            "sent messages",
            "sent mail",
            "\u{e9}l\u{e9}ments envoy\u{e9}s",
            "messages envoy\u{e9}s",
            "envoy\u{e9}s",
            "gesendete elemente",
            "gesendete objekte",
            "gesendet",
            "elementos enviados",
            "enviados",
            "posta inviata",
            "itens enviados",
            "verzonden items",
        ],
    ),
    (
        Role::Drafts,
        &[
            "drafts",
            "brouillons",
            "entw\u{fc}rfe",
            "borradores",
            "bozze",
            "rascunhos",
            "concepten",
        ],
    ),
    (
        Role::Trash,
        &[
            "trash",
            "deleted items",
            "deleted messages",
            "\u{e9}l\u{e9}ments supprim\u{e9}s",
            "corbeille",
            "gel\u{f6}schte elemente",
            "gel\u{f6}schte objekte",
            "papierkorb",
            "elementos eliminados",
            "posta eliminata",
            "cestino",
            "itens exclu\u{ed}dos",
            "verwijderde items",
        ],
    ),
    (
        Role::Junk,
        &[
            "junk",
            "junk email",
            "junk e-mail",
            "spam",
            "bulk mail",
            "courrier ind\u{e9}sirable",
            "ind\u{e9}sirables",
            "junk-e-mail",
            "correo no deseado",
            "posta indesiderata",
            "lixo eletr\u{f4}nico",
            "ongewenste e-mail",
        ],
    ),
    (
        Role::Archive,
        &[
            "archive", "archives", "archiv", "archivo", "archivio", "arquivo", "archief",
        ],
    ),
];

/// The role of the folder at `path`. Only a topmost folder has one: "Sent"
/// inside a client's folder is that client's.
pub(crate) fn role_of(path: &[String]) -> Option<Role> {
    let [name] = path else {
        return None;
    };
    // macOS writes accents as separate marks in file names.
    let name = compose(&name.trim().to_lowercase());
    NAMES
        .iter()
        .find(|(_, names)| names.contains(&name.as_str()))
        .map(|(role, _)| *role)
}

/// `name` with the accents of the names above as single characters.
fn compose(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        let joined = match (out.chars().next_back(), c) {
            (Some('e'), '\u{301}') => Some('\u{e9}'),
            (Some('i'), '\u{301}') => Some('\u{ed}'),
            (Some('i'), '\u{302}') => Some('\u{ee}'),
            (Some('o'), '\u{302}') => Some('\u{f4}'),
            (Some('u'), '\u{308}') => Some('\u{fc}'),
            (Some('o'), '\u{308}') => Some('\u{f6}'),
            _ => None,
        };
        if let Some(joined) = joined {
            out.pop();
            out.push(joined);
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_topmost_folder_with_a_known_name_has_a_role() {
        let role = |path: &[&str]| {
            let path: Vec<String> = path.iter().map(|part| (*part).to_owned()).collect();
            role_of(&path)
        };
        assert_eq!(role(&["INBOX"]), Some(Role::Inbox));
        assert_eq!(role(&["\u{c9}l\u{e9}ments envoy\u{e9}s"]), Some(Role::Sent));
        assert_eq!(role(&["Envoye\u{301}s"]), Some(Role::Sent));
        assert_eq!(role(&["Clients", "Sent"]), None);
        assert_eq!(role(&["Clients"]), None);
    }
}
