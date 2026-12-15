//! Pass one URL directly to Windows. A command interpreter splits OAuth
//! parameters at '&' and may expand percent-encoded text as variables.
use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

pub(crate) fn browser(url: &str) -> io::Result<()> {
    open(url, false)
}

pub(crate) fn message_link(url: &str) -> io::Result<()> {
    open(url, true)
}

fn encode_link(url: &str, allow_mailto: bool) -> io::Result<Vec<u16>> {
    let allowed = url.starts_with("https://")
        || url.starts_with("http://")
        || (allow_mailto && url.starts_with("mailto:"));
    if !allowed || url.chars().any(char::is_control) || url.contains('"') {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    Ok(url.encode_utf16().chain([0]).collect())
}

fn open(url: &str, allow_mailto: bool) -> io::Result<()> {
    let link = encode_link(url, allow_mailto)?;
    // SAFETY: Both strings are NUL-terminated UTF-16 and remain live through
    // the call. There are no separate command arguments or working directory.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            windows_sys::core::w!("open"),
            link.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        // Never put a sign-in URL, state, or login hint in the diagnostic.
        return Err(io::Error::other(format!(
            "ShellExecuteW ({})",
            result as isize
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microsoft_urls_are_passed_intact_as_one_wide_string() {
        for endpoint in [
            "common/oauth2/v2.0/authorize",
            "example.org/v2.0/adminconsent",
        ] {
            let url = format!(
                "https://login.microsoftonline.com/{endpoint}?client_id=demo&redirect_uri=http%3A%2F%2F127.0.0.1%3A17248&scope=Mail.ReadWrite%20offline_access&state=state&code_challenge=challenge&login_hint=demo%40example.org"
            );
            let mut encoded = encode_link(&url, false).unwrap();
            assert_eq!(encoded.pop(), Some(0));
            assert_eq!(String::from_utf16(&encoded).unwrap(), url);
        }
    }

    #[test]
    fn only_message_links_can_open_mail_and_control_characters_are_rejected() {
        assert!(encode_link("mailto:demo@example.org", true).is_ok());
        assert!(encode_link("mailto:demo@example.org", false).is_err());
        for value in [
            "file:///example",
            "https://example.org/\0bad",
            "https://example.org/\n",
            "https://example.org/\"",
        ] {
            assert!(encode_link(value, true).is_err());
        }
    }
}
