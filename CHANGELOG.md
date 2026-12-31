# Courly release notes

## 0.2.43 (2026-12-31)

- Remember the last writing font and point size chosen on selected text for future messages and replies. Heading sizes remain local.

## 0.2.42 (2026-12-30)

- Remove the cached Microsoft draft entry together with its local link once the server confirms the discard. Preserve other drafts in the same conversation.
- Keep drafts in transit out of the editor. Warn before sending the same message again during the next ten minutes and collapse duplicate recipient chips on reopened drafts.

## 0.2.41 (2026-12-30)

- Include the full recovered original below the reply and signature, with the Outlook separator and message header. Keep snippets and missing-content notices out of the sent mail.

## 0.2.40 (2026-12-30)

- Show the original below the reply when a draft lacks its quote and the source message is available locally. Keep recovered context out of the outgoing message.
- Click an attachment in the composer to preview it with Quick Look on macOS.

## 0.2.39 (2026-12-30)

- Keep trashed drafts out of All Accounts when the provider removes or replaces their message ID.
- Avoid saving a second copy just for focusing or selecting text in a draft.
- Fall back to plain text when the keyboard clipboard supplies empty HTML.

## 0.2.38 (2026-12-30)

- Keep formatting and links when pasting HTML into a message from the keyboard, toolbar or context menu.

## 0.2.37 (2026-12-26)

- Restore a Courly backup into an IMAP, Microsoft or Gmail account: choose a restore point, check that its archives are intact, then bring back every message the account no longer holds, with its folder, date and read state.
- Import Outlook data files (.pst, .ost), mbox files, single messages, and Apple Mail, Thunderbird or Maildir folders with their folder tree. Imports pause, resume and never file a message the account already holds.
- Back up Gmail accounts, and move a mailbox into one.
- Backup archives now carry the list of their messages with folder, date, read state and labels. Older archives can still be restored.

## 0.2.36 (2026-12-26)

- Show the full text and every recipient of a message an assistant asks to send, and ask again when the draft, its recipients or its attachments change before approval. A reply stays tied to the message it answers.

## 0.2.35 (2026-12-24)

- Separate connection interruptions from mailbox and folder alerts on Mac. Retry sync after reconnecting and keep sign-in and subscription warnings visible.

## 0.2.34 (2026-12-23)

- Keep sender details together and expand recipients in place. Show forwarded messages under the accompanying note and open them automatically when there is no note.

## 0.2.33 (2026-12-23)

- Fold each conversation card independently, including quoted history. Align the chevron with message actions and let empty header space toggle the card without intercepting addresses or buttons.

## 0.2.32 (2026-12-22)

- Show persistent mailbox and folder sync problems across providers in the existing account indicator and dismissible alert. Verify recovery per account and folder, without treating quiet inboxes or canceled checks as failures.

## 0.2.31 (2026-12-22)

- Restore button padding and prevent background colors from spilling into the margins of HTML messages. Keep table rows visible in narrow reading panes.
- Show a warning for each Exchange mailbox that refuses access because of its license. Keep the account indicator visible until access returns, including in single-account view.
- Use the application version for both version fields in private macOS builds.
