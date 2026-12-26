//! mbox files, read one message at a time.

use std::fs::File;
use std::io::{self, BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::path::Path;

/// A message's part of the file, its separator line left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Span {
    start: u64,
    len: u64,
}

/// Whether `line` starts a message: `From <sender> <date>`. The time and the
/// year are what tell it from a sentence starting with "From" that a
/// careless program left unquoted.
pub(super) fn is_separator(line: &[u8]) -> bool {
    let digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    let is_time = |word: &[u8]| {
        word.len() >= 4
            && word.contains(&b':')
            && word
                .split(|b| *b == b':')
                .all(|part| part.len() <= 2 && digits(part))
    };
    let is_year = |word: &[u8]| word.len() == 4 && digits(word);
    let words = || line.split(u8::is_ascii_whitespace).skip(2);
    line.starts_with(b"From ") && words().any(is_time) && words().any(is_year)
}

/// Where each message of the file is.
pub(super) fn spans(path: &Path) -> io::Result<Vec<Span>> {
    let mut reader = BufReader::with_capacity(1 << 20, File::open(path)?);
    let mut spans: Vec<Span> = Vec::new();
    let mut line = Vec::new();
    let mut at = 0u64;
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)? as u64;
        if read == 0 {
            return Ok(spans);
        }
        at += read;
        if is_separator(&line) {
            spans.push(Span { start: at, len: 0 });
        } else if let Some(last) = spans.last_mut() {
            last.len += read;
        }
    }
}

/// One message, its quoted "From" lines unquoted and the blank line before
/// the next separator dropped.
pub(super) fn read(path: &Path, span: Span) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(span.start))?;
    let mut bytes = Vec::new();
    file.take(span.len).read_to_end(&mut bytes)?;
    let mut raw = Vec::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        let quotes = line.iter().take_while(|b| **b == b'>').count();
        let quoted = quotes > 0 && line[quotes..].starts_with(b"From ");
        raw.extend_from_slice(&line[usize::from(quoted)..]);
    }
    if raw.ends_with(b"\r\n\r\n") {
        raw.truncate(raw.len() - 2);
    } else if raw.ends_with(b"\n\n") {
        raw.pop();
    }
    Ok(raw)
}
