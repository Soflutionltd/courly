<p align="center">
  <img src="assets/readme/banner.svg" alt="Courly: mail, calendar and contacts in one desktop app" width="100%">
</p>

<p align="center">
  <a href="https://github.com/Soflutionltd/courly/releases/latest/download/Courly.dmg"><img src="assets/readme/download-macos.svg" alt="Download Courly for Mac" height="56"></a>
</p>

<p align="center">
  <a href="https://github.com/Soflutionltd/courly/releases/latest"><img src="https://img.shields.io/github/v/release/Soflutionltd/courly?color=16B3B0&label=version" alt="Latest version"></a>
  <a href="https://github.com/Soflutionltd/courly/releases"><img src="https://img.shields.io/github/downloads/Soflutionltd/courly/total?color=16B3B0" alt="Total downloads"></a>
  <a href="https://github.com/Soflutionltd/courly/stargazers"><img src="https://img.shields.io/github/stars/Soflutionltd/courly?color=0E8F8C" alt="GitHub stars"></a>
  <img src="https://img.shields.io/github/languages/top/Soflutionltd/courly?color=0E8F8C" alt="Top language">
  <a href="https://github.com/Soflutionltd/courly/commits/main"><img src="https://img.shields.io/github/last-commit/Soflutionltd/courly?color=16B3B0" alt="Last commit"></a>
  <img src="https://img.shields.io/badge/macOS-13%2B%20%C2%B7%20Apple%20silicon%20%26%20Intel-22C97A?logo=apple&logoColor=white" alt="macOS 13 or later, Apple silicon and Intel">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-PolyForm%20Shield%201.0.0-16B3B0" alt="License: PolyForm Shield 1.0.0"></a>
</p>

<p align="center">
  <img src="assets/readme/screenshot-inbox.jpg" alt="Courly with the built-in demo data: accounts in a sidebar, the message list and a conversation" width="100%">
</p>

---

**Courly** is a desktop client for mail, calendar and contacts on macOS, written in Rust. It is a fork of [Ratatoskr](https://github.com/folknor/ratatoskr) by folknor, published by Soflution.

**Status: early, pre-1.0 (0.2.x).** Signed builds for macOS are published on GitHub Releases, often several a day. Microsoft 365 and Outlook.com accounts are the path the maintainer uses. IMAP and JMAP are implemented and covered by automated tests against scripted servers. Several things this project used to announce are not usable yet: sign-in with a Google account and CalDAV calendars ([What it does](#what-it-does)). The project has one maintainer and has not been audited by a third party.

## Is it for you?

- **Yes, if** you use a Mac, your mail is on Microsoft 365 or Outlook.com (or on an IMAP or JMAP server, and you are ready to report what breaks), and you accept software that changes every week.
- **Probably not, if** your main mailbox is a Google account. The public source contains no Google OAuth client ID, so the Google sign-in of the add-account screen has nothing to sign in with ([details](#accounts-and-protocols)).
- **Probably not, if** you need Exchange on your own servers (EWS or ActiveSync), CalDAV calendars, PGP or S/MIME, or a client that has been through a security audit.
- **Windows x64 preview.** Download the [portable ZIP](https://github.com/Soflutionltd/courly/releases/tag/windows), extract it to a writable local folder and start `courly.exe`. For versions before 0.2.27, install the current ZIP manually once to migrate. Further updates require a signed archive with the matching version. There is no Authenticode signature. Keep your existing mail client during evaluation.

Systems include macOS 13 or later for Apple silicon or Intel, and an experimental Windows x64 build. Interface in English and French.

## Performance

| Client | Memory (`phys_footprint`, all processes) | HTML rendering engine | Measured dataset |
| --- | --- | --- | --- |
| **Courly** | **50.0 - 52.0 MiB** idle / background (app 34.6 - 35.0 MiB + service 15.5 - 17.3 MiB); **83 MiB** minimized to Dock after active Retina (app 66 MiB + service 17 MiB); **97 MiB** active `2560x1600` Retina window (**103 MiB** with All Mail + HTML newsletter loaded) | Blitz (static Rust engine, no JS) | 4 accounts, 501 threads, 1,462 messages (`dev-seed`) |
| **Flectar Mail** (`v0.1.0-beta.1`, macOS arm64) | **85.5 MiB** (1 process: 48 MB Malloc Large + 16 MB CoreAnimation + 13 MB Malloc Small) | CPU rasterizer | 0 accounts, 0 messages (no shared test IMAP account provisioned) |

Measured on 2026-12-06 on the same Apple Silicon Mac using macOS `/usr/bin/footprint` (`phys_footprint` summed across every process of each client, 60 s idle across two passes; second scenario minimized to the Dock for 30 s). Cold start of Courly from service `boot.ready` to inbox loaded: 152 - 185 ms (`boot.ready` 65 - 107 ms; 600 - 1,024 ms when generating the `dev-seed` database from scratch). Full methodology and per-optimization breakdown are recorded in `docs/performance.md`.

## Before you install

- **License.** Source-available, not open source: [PolyForm Shield 1.0.0](LICENSE). You may read, build, use and modify the code, including inside a company. You may not use it to provide a product that competes with Courly. See [License and attribution](#license-and-attribution).
- **Origin of the code.** According to [NOTICE](NOTICE), Courly was forked from Ratatoskr on 29 October 2026; the public history cannot confirm that date. Its protocol engine (`crates/conduit`) comes from [bifrost](https://github.com/folknor/bifrost) by the same author, which itself descends from `jmap-client` (Stalwart Labs), `lettre` and `daaki-imap`. The rendering uses a fork of [iced](https://github.com/iced-rs/iced) and of [sluggrs](https://github.com/folknor/sluggrs). How much of the code was written after the fork has not been measured. The public git history of this repository starts on 20 November 2026 with one commit that holds the whole tree.
- **Signed macOS binary.** Releases are built by `scripts/release-macos.sh`. It signs the app with the Developer ID certificate of Soflution (team `TB8CC687M3`), submits it to Apple for notarization, and stops if Gatekeeper does not accept the result. To check a download yourself: `spctl --assess --type open --context context:primary-signature -v Courly.dmg`.
- **Updates.** While it runs, Courly asks GitHub for `latest.json` every 3 minutes. A new version is downloaded from this repository's releases only, and its minisign signature is checked against a public key built into the app. Courly asks before installing. "Install updates automatically" is off by default.
- **What keeps running.** Closing the window hides Courly and it keeps receiving mail; Quit stops it. This is a setting ("Receive mail with the window closed", on by default). Courly installs no login item and no background service of its own. It starts one child process (the sync service) and, for translation, a helper. Both end with the app.
- **Permissions.** macOS asks for access to Contacts, so that the people of your address book appear in search and suggestions.
- **An agent server you can switch on.** Courly contains a local [MCP](https://modelcontextprotocol.io) server that lets an AI agent on the same computer read and file your mail. It is off by default ([Your data](#your-data)).

## Install

1. Download [`Courly.dmg`](https://github.com/Soflutionltd/courly/releases/latest/download/Courly.dmg) from the latest release.
2. Open it and double-click **Courly**. It copies itself to your **Applications** folder and starts. Dragging it onto Applications works too.

One download serves Apple silicon and Intel Macs.

To look around without connecting a mailbox, build from source with the demo data ([Build from source](#build-from-source)).

## What it does

### Accounts and protocols

"Mock-tested" means covered by automated tests against scripted servers. No automated test runs against a live provider.

| Account | Sign-in | Mail | Calendar | Contacts |
| --- | --- | --- | --- | --- |
| **Microsoft 365, Outlook.com, Exchange Online** (Microsoft Graph) | Microsoft sign-in in your browser, with an app registration owned by Soflution. Your organisation may require an administrator to approve it. | Sync, send, move, archive, delete, read and flag state, categories, folders. | Read, create, edit, delete, answer invitations. | Read, create, edit, delete. |
| **IMAP + SMTP** (any server; preset for iCloud) | Password. iCloud needs an app-specific password. | Mock-tested: sync with IDLE, send through SMTP, move, flags, keywords, folders. | Not available. | CardDAV only, see below. |
| **JMAP** (Fastmail and others) | Password or app password. | Mock-tested: sync with push over WebSocket, send, move, flags, keywords, folders. | When the server offers JMAP calendars. | When the server offers JMAP contacts. |
| **Gmail API** | **Not usable as published.** The source holds no Google OAuth client ID, and the sign-in asks for Gmail scopes only. | Implemented and mock-tested, but not reachable without a sign-in. | Not usable: the calendar scope is not requested. | Not usable: the contacts scope is not requested. |
| **CalDAV** | | | **Not usable yet.** The client exists, but no account created from the interface is routed to it. | |
| **CardDAV** | Only on an IMAP account, through the "CalDAV" fields of its settings. | | | Partly. The password typed there is stored unencrypted. |
| **Exchange on your own servers** (EWS, ActiveSync) | Not supported. | | | |

A Gmail mailbox may be reachable as a plain IMAP account with a Google app password, through manual setup. This was not tested for this page.

Microsoft mailboxes are polled, every 2 seconds by default. The settings offer 2, 15 or 60 seconds. IMAP uses IDLE and JMAP uses push.

### Features

| Feature | Status |
| --- | --- |
| Several accounts in one sidebar, unified inbox, favorites, pinned searches | Works |
| Conversation threading, chat-style view of the exchange with one person | Works |
| Full-text search, with people and messages suggested as you type | Works on the mail stored on your Mac. A message not yet synced is not found. |
| Search inside attachments | Partly. Only attachments already downloaded, and only PDF, DOCX, XLSX, PPTX, plain text and HTML. No OCR of images. |
| Smart folders with a query language, command palette, keyboard shortcuts | Works |
| Snooze, pins, flags | Works. Snooze is local: other mail clients do not see it. |
| Labels and categories | Applying them works. Creating one on the server is implemented for Gmail labels only. |
| Rich text editor, signatures, recipient suggestions, attachments | Works |
| Spelling and grammar proofreading (English and French) | Works on the device while composing |
| Drafts | Synced to the server's Drafts folder (IMAP, JMAP, Microsoft Graph, Gmail) and cleaned up when sent. Local drafts remain visible offline until synced. |
| Shrinking photos before sending | Works. Toggle "Shrink photos" in the compose attachment strip to resize photos over 1600 px to JPEG and strip EXIF/GPS metadata, with before/after size preview. |
| Scheduled send ("Send later") | Works. Presets and custom date/time picker in compose; native scheduling on Microsoft Graph and JMAP, local Service queue on IMAP and Gmail, with a Scheduled sidebar view to review or cancel. |
| Read receipts | Asking for one works. Courly does not send one back unless you change its policy. |
| Month, week and day calendar views, invitations answered from the message | Works on Microsoft and JMAP accounts. The invitation must belong to a synced calendar. |
| Contact import from CSV, Excel (`.xlsx`) and vCard files | Works |
| Mail archive import (`.eml`, `.emlx`, `mbox`, Apple Mail, Thunderbird, Maildir) | Works in Settings > Backup and migration, with automatic `Message-ID` deduplication. |
| Whole-mailbox migration, encrypted ZIP backups, cross-account drag-and-drop | Works |
| Mail rules engine | Works |
| Translation of messages and compose text | Works on macOS, on the device, through Apple's translation framework |
| Built-in AI assistant (thread summaries, suggested replies, compose rewrite) | Works, off by default (Settings > AI). Supports local Ollama/OpenAI-compatible servers as well as OpenAI, Claude and Gemini API keys. |
| Unsubscribe from the reading pane, phishing warnings, sender logos | Works |
| Light and dark themes, text size, density | Works |
| Large file links (OneDrive, Google Drive, Gofile) | Works. Files over 18 MiB automatically switch to a download link (or click the cloud toggle on any attachment). Microsoft accounts upload to OneDrive (`Files.ReadWrite`), Gmail accounts to Google Drive (`drive.file`), and IMAP/JMAP accounts fall back to Gofile (anonymous public link retained 10 days of inactivity). |
| Automatic replies | Not available in the interface. |
| PGP, S/MIME | Not implemented |

Speed has not been benchmarked, so this page makes no claim about it. The interface is drawn with [iced](https://iced.rs) and wgpu, and HTML mail is rendered by [Blitz](https://github.com/DioxusLabs/blitz), not by a browser engine. Printing is the exception: it goes through the system's WebKit.

<table>
  <tr>
    <th width="50%">Light</th>
    <th width="50%">Dark</th>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/readme/screenshot-inbox.jpg" alt="Courly in light theme" width="100%">
    </td>
    <td width="50%" valign="top">
      <img src="assets/readme/screenshot-dark.jpg" alt="Courly in dark theme" width="100%">
    </td>
  </tr>
</table>

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/readme/screenshot-search.jpg" alt="Search suggesting people and messages" width="100%">
    </td>
    <td width="50%" valign="top">
      <img src="assets/readme/screenshot-compose.jpg" alt="The compose pane with the rich text editor" width="100%">
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/readme/screenshot-calendar.jpg" alt="The month view of the calendar" width="100%">
    </td>
    <td width="50%" valign="top">
      <img src="assets/readme/screenshot-themes.jpg" alt="Appearance settings and built-in themes" width="100%">
    </td>
  </tr>
</table>

All screenshots show the built-in demo data, not a real mailbox. The Gmail account they show is part of that demo data.

## Your data

### What is stored, and where

Everything is in `~/Library/Application Support/com.soflution.mail/`:

| What | Where | Protection |
| --- | --- | --- |
| Accounts, message headers, contacts, calendar events, settings | `courly.db` (SQLite) | Not encrypted |
| Message bodies, inline images, attachments | `bodies.db`, `inline_images.db`, `attachment_packs/` | Compressed, not encrypted |
| Search index | `search_index/` | Not encrypted |
| OAuth tokens, IMAP, SMTP and JMAP passwords | `courly.db` | Encrypted with AES-256-GCM |
| The key for those credentials | `courly.key`, in the same folder, readable by your user only | A file, not the macOS Keychain |
| The CalDAV / CardDAV password | `courly.db` | **Not encrypted** |
| The token of the agent server, if you switch it on | macOS login Keychain, service `com.soflution.mail.mcp` | Keychain |

The encryption key sits next to the database. It protects the credentials if the database file alone is copied. It does not protect them from a program running as your user, or from someone who can read your home folder. The mail itself is stored unencrypted: turn on FileVault.

### What leaves your computer

The desktop app has no Courly server, no account to create with Soflution, no telemetry and no crash reporting. Mail travels between your Mac and your mail providers. Apart from that, the app makes these connections:

| When | To | What is sent |
| --- | --- | --- |
| Every 3 minutes while running | `github.com` | A request for the update manifest. It carries the User-Agent `Courly/<version>` and no account or device identifier. |
| Adding an account | Your mail domain | DNS lookups, then requests to `autoconfig.<your domain>` and `<your domain>/.well-known/...` that carry your email address. |
| Signing in to Microsoft | `login.microsoftonline.com` | The OAuth sign-in, in your browser. Courly listens on `127.0.0.1:17248` for the answer. |
| Sender logos (on by default, can be switched off in Settings) | DNS, and the website of the sender's domain | A request for the domain's BIMI record and site icons. Only for senders you have known for 30 days or who are contacts, and whose mail passes DMARC. That website sees your IP address. |
| Domain expiry alert (on by default, can be switched off in Settings) | `data.iana.org`, then the registry of your domain | Once a day, the domain name of your own addresses. Skipped for mailbox providers such as gmail.com. |
| You allow remote images in a message | The servers named in the message | Image requests. Remote images are blocked by default. Images recognised as tracking pixels are skipped even when you allow the rest. |
| You click Unsubscribe | The mailing list's server | The unsubscribe request, or a message to the list. |
| You click a link | Your browser | The link, with known tracking parameters removed. |
| You print a message | The servers named in the message | The message's HTML is handed as received to the system's WebKit, with scripts off and no sanitizing pass. WebKit loads every remote resource the message refers to: images, style sheets, fonts, backgrounds. |
| You send a file as a cloud link on an IMAP or JMAP account | `upload.gofile.io` | The attachment bytes and filename, uploaded to an anonymous Gofile link (retained 10 days of inactivity). Microsoft and Google accounts upload to your own OneDrive or Google Drive instead. |

### AI

- **Agent server (MCP).** Off by default. Switched on in Settings, it listens on `127.0.0.1:47831` and requires a bearer token. An agent that holds the token can list accounts and folders, search and read every message and attachment, create drafts, move messages (to any folder, the archive or the trash), flag and label them, create folders, and save attachments to a folder. It has no tool to send mail or to delete permanently, but moving to the trash is within its reach, and a server may empty the trash on its own schedule. Whatever the agent reads goes to the model provider of that agent, outside Courly's control. An email can contain text written to mislead an agent: keep the agent's write tools on manual approval.
- **Built-in AI assistant.** Off by default in Settings > AI. When enabled, you pick either a local server (Ollama, LM Studio or any OpenAI-compatible endpoint) or your own API key for OpenAI, Claude or Gemini (encrypted at rest in `courly.db` with AES-256-GCM). Nothing is sent unless you explicitly click Summarize on a thread or a rewrite action in compose.
- **Translation** runs on the Mac. Nothing is sent.

### The web client in `web/`

The repository also holds an experimental browser client for Microsoft mailboxes. It is separate from the desktop app and works differently: it signs in through an account service that stores encrypted Microsoft tokens on a server. See [web/README.md](web/README.md).

## Uninstall

1. Quit Courly and move `/Applications/Courly.app` to the Trash.
2. Delete the data: `rm -rf ~/Library/Application\ Support/com.soflution.mail ~/Library/Preferences/com.soflution.mail.plist`. This removes the local copy of your mail, the credentials and the key. Mail on your servers is untouched; unsynced local drafts that have not reached the server yet are lost.
3. If you switched the agent server on: `security delete-generic-password -s com.soflution.mail.mcp`.
4. Withdraw the access you granted: remove "Courly" from the app permissions of your Microsoft account, and revoke any app password you created for IMAP or JMAP.
5. Optional: `tccutil reset AddressBook com.soflution.mail` forgets the Contacts permission.

## Known limits

- **No third-party audit.** Nobody outside the project has reviewed the code or the releases. See [SECURITY.md](SECURITY.md).
- **One maintainer, frequent releases.** Versions follow each other within hours. There is no stable channel and no changelog file: each [release](https://github.com/Soflutionltd/courly/releases) carries a short note.
- **Google accounts** cannot sign in with the published source, as described above.
- **Mail at rest is not encrypted** by Courly, and the credential key is a file beside the database.
- **The CalDAV / CardDAV password is stored in clear** in the database.
- **Drafts stay on this Mac.**
- **Printing loads remote content** (images, style sheets, fonts) even when remote images are blocked in the reading pane.
- **Tests.** CI runs clippy and the unit tests on macOS for each change. The end-to-end sync scenarios need a mock server that is not in this repository and do not run in CI. Nothing is tested automatically against live Microsoft, Google, IMAP or JMAP servers.
- **Windows x64.** The portable package is cross-compiled on the Soflution VPS with `scripts/portable-windows.sh` and signed separately using `scripts/sign-windows.sh`. Update checks target the dedicated `windows` release. Smoke tests under Wine do not cover a native Windows installation or a real mailbox. There is no distributed Linux build.
- **How this page was checked.** Its statements were compared with the source at version 0.2.21, mostly by reading the code, not by running each feature. If the code and this page disagree, please open an issue.

## Build from source

Courly builds against two sibling repositories at fixed commits, the same ones CI uses (`.github/workflows/build.yml`):

```sh
mkdir courly-workspace && cd courly-workspace
git clone https://github.com/Soflutionltd/courly.git
git clone https://github.com/Soflutionltd/sluggrs.git
git -C sluggrs checkout b51be5c7044c801182cafd702b831a9f3edf708c
git clone https://github.com/Soflutionltd/iced.git sluggrs/repos/iced
git -C sluggrs/repos/iced checkout 9b74a21dadb0359f32ee3f9e6143b960530476a3

cd courly
cargo +1.99.0 run -p runner --features dev-seed   # demo data, no account needed
cargo +1.99.0 build --release -p runner           # optimised build, binary `courly`
```

CI and the release script use [Rust](https://rustup.rs) 1.99.0; the manifest declares 1.97 as the minimum (`rust-version`), which is not tested. On macOS you also need the Xcode command line tools. A build you make yourself is not signed and has no translation helper.

### Layout

| Part | Crates | Built on |
| --- | --- | --- |
| Interface | `app`, `rte`, `mail-html`, `cmdk`, `iced-drop` | iced, wgpu, Blitz (vendored in `vendor/blitz-dom`) |
| Service | `service`, `sync`, `core`, `calendar`, `smart-folder` | Tokio |
| Storage and search | `db`, `db-read`, `stores`, `seen`, `search` | SQLite (rusqlite), zlib, tantivy |
| Protocols | `crates/conduit`: Gmail API, Microsoft Graph, IMAP, SMTP, JMAP, CalDAV, CardDAV | A workspace of its own |
| Attachments and import | `squeeze`, `import` | mozjpeg, oxipng, lopdf |

The interface never writes to the database: changes go through the service process. Message actions are applied locally first and then sent to the provider. Folder and label changes go to the provider first.

The files `AGENTS.md`, `CLAUDE.md`, `TODO.md`, `PRODUCT.md`, `DESIGN.md`, `UI.md`, `LLM.md` and the `docs/` and `reference/` folders are working notes, many inherited from Ratatoskr. They describe intentions and history, not the state of a release.

## Contributing

Bug reports and pull requests are welcome.

1. Open an issue to describe the bug or the change.
2. Fork the repository and open a pull request.
3. On your first pull request, a bot asks you to sign the [Contributor License Agreement](CLA.md) with a one-line comment. You keep the copyright to your work, and you give Soflution the right to distribute it under any license, including a commercial one.

Before sending, run `cargo +1.99.0 clippy --workspace --all-targets` and `cargo +1.99.0 test --workspace --lib`.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## License and attribution

Courly is **source-available** under the [PolyForm Shield License 1.0.0](LICENSE). It is not an open source license.

| Action | Allowed? |
| --- | --- |
| Use Courly for free, including at work | Yes |
| Modify the code for your own use | Yes |
| Redistribute with the same license | Yes |
| Sell or offer a competing product (even free, even rewritten from this code) | No |

That table is a summary. The [license text](LICENSE) is what counts. For the Courly name, logo and app identifier, see [TRADEMARKS.md](TRADEMARKS.md).

Courly is derived from [Ratatoskr](https://github.com/folknor/ratatoskr), and its protocol engine from [bifrost](https://github.com/folknor/bifrost), both by folknor. The code as published upstream remains available under its original license (Apache 2.0 for Ratatoskr; Apache 2.0 or MIT for bifrost). Changes made by Soflution since the fork are under PolyForm Shield. [NOTICE](NOTICE) and [crates/conduit/NOTICE](crates/conduit/NOTICE) give the details and name the earlier projects bifrost builds on. Third-party libraries keep their own licenses, listed in `THIRD-PARTY-LICENSES.html` inside the app.

`vendor/blitz-dom` is a copy of a crate of [Blitz](https://github.com/DioxusLabs/blitz). Its manifest declares `MIT OR Apache-2.0`, but the folder holds no license file of its own.

<p align="center">
  <sub>Published by <a href="https://github.com/Soflutionltd">Soflution</a></sub>
</p>
