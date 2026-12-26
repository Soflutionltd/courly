# pst

Reads Outlook data files (`.pst`, `.ost`) as Microsoft's open specification
[MS-PST] lays them out. The writer is used by the tests, to make files to read.

This crate is `crates/pst` of MailCraft (https://github.com/ZIDAN44/mailcraft),
taken at commit 1833531f521ce24115c0daba18cfe40d39feb5c6, copyright 2026 Zinadin
Zidan and the MailCraft contributors, used under the MIT license
(`LICENSE-MIT`). Unlike the rest of Courly it stays under that license.

Changes made here: the crate's name, its formatting, `File::sync_all` in place
of MailCraft's own sync helper, its two hand-run measuring tests left out, `code_page` added, and
`rtf` (Rich Text bodies) taken from MailCraft's `crates/mime` at the same commit.

[MS-PST]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-pst/
