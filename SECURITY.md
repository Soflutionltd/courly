# Security policy

## Reporting a vulnerability

Report it privately with GitHub's **[Report a vulnerability](https://github.com/Soflutionltd/courly/security/advisories/new)** form (Security tab of this repository). Please do not open a public issue for a vulnerability.

Say what you found, how to reproduce it, and which version of Courly you used. A sample message that triggers the problem helps, with real addresses replaced by `user@example.com`. The maintainer answers on the report itself, fixes confirmed vulnerabilities in a new release, and credits you in its notes unless you prefer otherwise.

## Supported versions

Only the latest release is supported. Courly is pre-1.0 and versions follow each other quickly; fixes are not backported. The app checks for a new version while it runs and offers to install it.

## What Courly does on your computer

Courly is a desktop app that runs with your user's rights. It is not sandboxed (the signed build uses the hardened runtime, and its only entitlement is access to the address book).

- **It stores your mail locally**, in `~/Library/Application Support/com.soflution.mail/`. Headers, bodies, attachments and the search index are not encrypted by Courly.
- **It stores your credentials in its database**, encrypted with AES-256-GCM. The key is a file, `courly.key`, in the same folder, readable by your user only. It is not in the macOS Keychain.
- **It stores the CalDAV / CardDAV password unencrypted** in the database. This is a known defect.
- **It connects to your mail providers** and to a short list of other hosts, each listed in the README under "Your data".
- **It updates itself** from this repository's GitHub releases.
- **It can run a local server for AI agents** (MCP), off by default.

## Threat model

### A hostile email

This is the main input an attacker controls.

- **Scripts.** HTML mail is rendered by a static engine (Blitz) that has no script support, forms or plugins. Nothing in a message is executed.
- **Remote content.** Remote images are blocked by default, so opening a message does not tell the sender it was read. When you allow them for a message, they are fetched directly from the servers the message names, and those servers see your IP address. Images recognised as tracking pixels are skipped even then.
- **Printing is weaker.** Printing hands the message's HTML, as received and without a sanitizing pass, to the system's WebKit with JavaScript off. WebKit loads every remote resource the message refers to (images, style sheets, fonts, backgrounds), whatever the remote image setting says. Printing a message can therefore tell its sender that it was opened, and it puts hostile HTML and CSS in front of WebKit.
- **Links.** A click opens the link in your browser, with known tracking parameters removed. Courly shows phishing warnings based on local checks of the sender and the links. These are heuristics: the absence of a warning is not a guarantee.
- **Sender logos.** A logo is what the sender's domain publishes (BIMI record or site icon). It is not certified by a third party. Courly shows one only for a sender you have known for 30 days or who is a contact, and whose mail passes DMARC.
- **Attachments.** Courly does not scan attachments for malware and does not execute them. Opening one hands it to the app macOS associates with its type. Text is extracted from PDF and Office attachments for search, with libraries written in Rust; a malformed file is an input to those parsers.
- **Unsubscribe.** Acting on a list header tells the sender the address is read. Courly offers it only when the message's DKIM check did not fail.
- **Text aimed at an AI agent.** If you switch the agent server on, the content of a message reaches the agent as data. A message can contain text written to make an agent act. See below.

### The agent server (MCP)

Off by default. When on, it listens on `127.0.0.1` only (port 47831 unless changed), refuses a `Host` header that does not name that loopback address (DNS rebinding), and requires a random 32-byte bearer token kept in the macOS login Keychain. Its tools read mail and attachments, create drafts, move, flag and label messages, create folders and save attachments to a folder; saving into places where a file would be executed or read as configuration is refused. It has no tool that sends mail or deletes permanently. The move tool can send messages to the trash, which amounts to deleting them once the trash is emptied, by you or by the server. Every call is logged in the database.

What it does not protect against: an agent that holds the token can read the whole mailbox, and what it reads goes to that agent's model provider. An agent misled by the text of an email can use the write tools. Keep them on manual approval in your agent.

### Someone with access to your Mac

Courly does not defend against a program running as your user or against someone who can read your home folder: the mail is stored unencrypted, and the key that decrypts the credentials is a file beside the database. Use FileVault and a locked session.

### The network

Connections to mail providers use TLS through the system's TLS library. OAuth sign-in happens in your browser with PKCE; Courly receives the answer on `127.0.0.1:17248`. Courly has no certificate pinning.

### Updates

The app downloads a new version only from `https://github.com/Soflutionltd/courly/releases/download/`, and installs it only if its minisign signature matches a public key built into the app. Releases are signed with a Developer ID certificate and notarized by Apple. Someone who controlled both the maintainer's GitHub account and the update signing key could ship a malicious update; there is one maintainer and no second signer.

### Not implemented

End-to-end encryption (PGP, S/MIME), encryption of the local mail store, an app sandbox, and certificate pinning.

## State of review

Courly has one maintainer. No audit report by an outside security firm exists. Courly is a fork: the upstream projects named in [NOTICE](NOTICE) have not published an audit either, as far as this project knows. The source is public to read, and reports from outside are welcome.
