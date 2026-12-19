//! Import connection details only. Do not execute preferences or touch credentials.
use super::state::{AuthState, SecurityOption};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Candidate {
    pub email: String,
    pub name: String,
    pub auth: AuthState,
    pub oauth: bool,
}

fn security(value: &str) -> Option<SecurityOption> {
    match value {
        "3" => Some(SecurityOption::Tls),
        "2" => Some(SecurityOption::StartTls),
        _ => None,
    }
}

fn server_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn parse(source: &str) -> Vec<Candidate> {
    let mut prefs = BTreeMap::new();
    for line in source.lines() {
        let Some((key, raw)) = line
            .trim()
            .strip_prefix("user_pref(\"")
            .and_then(|line| line.strip_suffix(");"))
            .and_then(|pair| pair.split_once("\","))
        else {
            continue;
        };
        if !key.starts_with("mail.")
            || !matches!(
                key.rsplit('.').next(),
                Some(
                    "identities"
                        | "server"
                        | "type"
                        | "useremail"
                        | "fullName"
                        | "smtpServer"
                        | "defaultserver"
                        | "hostname"
                        | "port"
                        | "socketType"
                        | "try_ssl"
                        | "userName"
                        | "username"
                        | "authMethod"
                )
            )
        {
            continue;
        }
        let raw = raw.trim();
        let value = if let Ok(value) = serde_json::from_str::<String>(raw) {
            value
        } else if raw.bytes().all(|b| b.is_ascii_digit()) {
            raw.to_owned()
        } else {
            continue;
        };
        if value.len() <= 512 && !value.contains(char::is_control) {
            prefs.insert(key, value);
        }
    }
    let get = |key: &str| prefs.get(key).map(String::as_str);
    prefs
        .keys()
        .filter_map(|key| {
            let account = key.strip_suffix(".server")?.strip_prefix("mail.account.")?;
            let root = format!("mail.account.{account}");
            let incoming = format!("mail.server.{}", get(key)?);
            if get(&format!("{incoming}.type"))? != "imap" {
                return None;
            }
            let identity = get(&format!("{root}.identities"))?
                .split(',')
                .next()?
                .trim();
            let identity = format!("mail.identity.{identity}");
            let email = get(&format!("{identity}.useremail"))?.trim().to_lowercase();
            let (user, domain) = email.split_once('@')?;
            if user.is_empty() || user.contains(char::is_whitespace) || !server_name(domain) {
                return None;
            }
            let smtp = get(&format!("{identity}.smtpServer"))
                .filter(|id| !id.is_empty())
                .or_else(|| get("mail.smtp.defaultserver"))?;
            let outgoing = format!("mail.smtpserver.{smtp}");
            let imap = get(&format!("{incoming}.hostname"))?;
            let smtp = get(&format!("{outgoing}.hostname"))?;
            if !server_name(imap) || !server_name(smtp) {
                return None;
            }
            let imap_security = security(get(&format!("{incoming}.socketType"))?)?;
            let smtp_security = security(get(&format!("{outgoing}.try_ssl"))?)?;
            let port = |server: &str, default: &str| {
                get(&format!("{server}.port"))
                    .unwrap_or(default)
                    .parse::<u16>()
                    .ok()
                    .filter(|n| *n != 0)
                    .map(|p| p.to_string())
            };
            let username = get(&format!("{incoming}.userName"))
                .unwrap_or(&email)
                .to_owned();
            let smtp_username = get(&format!("{outgoing}.username"))
                .unwrap_or(&username)
                .to_owned();
            Some(Candidate {
                name: get(&format!("{identity}.fullName"))
                    .unwrap_or_default()
                    .into(),
                oauth: [incoming.as_str(), outgoing.as_str()]
                    .iter()
                    .any(|server| get(&format!("{server}.authMethod")) == Some("10")),
                email,
                auth: AuthState {
                    imap_host: imap.into(),
                    imap_security,
                    imap_port: port(
                        &incoming,
                        if imap_security == SecurityOption::Tls {
                            "993"
                        } else {
                            "143"
                        },
                    )?,
                    smtp_host: smtp.into(),
                    smtp_security,
                    smtp_port: port(
                        &outgoing,
                        if smtp_security == SecurityOption::Tls {
                            "465"
                        } else {
                            "587"
                        },
                    )?,
                    use_separate_smtp_credentials: username != smtp_username,
                    username,
                    smtp_username,
                    ..AuthState::default()
                },
            })
        })
        .collect()
}

fn scan(base: &Path) -> Vec<Candidate> {
    let Ok(profiles) = std::fs::read_dir(base) else {
        return Vec::new();
    };
    let mut candidates = BTreeMap::new();
    for entry in profiles.flatten().take(64) {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let file = entry.path().join("prefs.js");
        if !file
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() <= 4 * 1024 * 1024)
        {
            continue;
        }
        if let Ok(source) = std::fs::read_to_string(file) {
            for candidate in parse(&source) {
                candidates
                    .entry(candidate.email.clone())
                    .or_insert(candidate);
            }
        }
    }
    candidates.into_values().collect()
}

pub(super) fn discover() -> Vec<Candidate> {
    dirs::home_dir()
        .map(|home| scan(&home.join("Library/Thunderbird/Profiles")))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    const PROFILE: &str = r#"
user_pref("mail.account.account1.server", "server2");
user_pref("mail.account.account1.identities", "id4,id5");
user_pref("mail.server.server2.type", "imap");
user_pref("mail.server.server2.hostname", "in.example.org");
user_pref("mail.server.server2.socketType", 3);
user_pref("mail.server.server2.userName", "user");
user_pref("mail.identity.id4.useremail", "Alice@example.org");
user_pref("mail.identity.id4.smtpServer", "smtp1");
user_pref("mail.smtpserver.smtp1.hostname", "out.example.org");
user_pref("mail.smtpserver.smtp1.try_ssl", 2);
user_pref("mail.smtpserver.smtp1.username", "send");
user_pref("mail.smtpserver.smtp1.port", 2525);
"#;

    #[test]
    fn pairs_the_right_servers_and_does_not_import_credentials() {
        let found = parse(PROFILE);
        assert_eq!(found.len(), 1);
        let first = &found[0];
        assert_eq!(first.email, "alice@example.org");
        assert_eq!(first.auth.imap_port, "993");
        assert_eq!(first.auth.smtp_port, "2525");
        assert_eq!(first.auth.smtp_username, "send");
        assert!(first.auth.use_separate_smtp_credentials);
        assert!(first.auth.password.is_empty() && first.auth.smtp_password.is_empty());
        assert!(!first.auth.accept_invalid_certs);
        assert!(parse(&PROFILE.replace("imap", "pop3")).is_empty());
        assert!(parse(&PROFILE.replace("2525", "99999")).is_empty());
        assert!(parse(&PROFILE.replace("try_ssl\", 2", "try_ssl\", 0")).is_empty());
        assert!(parse(&PROFILE.replace("in.example.org", "invalid/path")).is_empty());
    }
}
