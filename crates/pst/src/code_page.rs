//! 8-bit text in the code page Outlook says it is in.

use encoding_rs::{Encoding, WINDOWS_1252};

/// The encoding of a Windows code page; `None` for one not known.
fn encoding(code_page: u32) -> Option<&'static Encoding> {
    let label = match code_page {
        874 | 1250..=1258 => format!("windows-{code_page}"),
        28591..=28606 => format!("iso-8859-{}", code_page - 28590),
        866 => "ibm866".into(),
        932 => "shift_jis".into(),
        936 => "gbk".into(),
        949 | 51949 => "euc-kr".into(),
        950 => "big5".into(),
        1200 => "utf-16le".into(),
        1201 => "utf-16be".into(),
        10000 => "macintosh".into(),
        20866 => "koi8-r".into(),
        20932 | 51932 => "euc-jp".into(),
        21866 => "koi8-u".into(),
        50220..=50222 => "iso-2022-jp".into(),
        54936 => "gb18030".into(),
        65001 => "utf-8".into(),
        _ => return None,
    };
    Encoding::for_label(label.as_bytes())
}

/// `bytes` as text. With no page, ASCII's or one not known, they are UTF-8
/// when valid, else Windows-1252.
pub fn decode(bytes: &[u8], code_page: u32) -> String {
    match encoding(code_page) {
        Some(encoding) => encoding.decode(bytes).0.into_owned(),
        None => std::str::from_utf8(bytes)
            .map_or_else(|_| WINDOWS_1252.decode(bytes).0.into_owned(), str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_reads_in_its_code_page() {
        assert_eq!(decode(&[0xE9], 1252), "\u{e9}");
        assert_eq!(decode(&[0xE9], 0), "\u{e9}");
        assert_eq!(decode("\u{e9}".as_bytes(), 0), "\u{e9}");
        assert_eq!(decode(&[0xC6], 1251), "\u{416}");
        assert_eq!(decode(&[0xE9], 28591), "\u{e9}");
        assert_eq!(decode(&[0x82, 0xA0], 932), "\u{3042}");
    }
}
