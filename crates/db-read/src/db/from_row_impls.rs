//! `FromRow` implementations for the main database types.
//!
//! Generated via `impl_from_row!` to match the existing hand-written
//! `row_to_*` functions. Types with non-trivial row mapping (e.g.
//! `DbMessage` which hardcodes `body_html`/`body_text` to `None`)
//! are intentionally excluded.

use super::from_row::FromRow;
use super::types::*;
use crate::impl_from_row;

// ── Account ─────────────────────────────────────────────────

impl_from_row!(DbAccount {
    id,
    email,
    display_name,
    avatar_url,
    access_token,
    refresh_token,
    token_expires_at,
    initial_sync_completed,
    last_sync_at,
    is_active,
    created_at,
    updated_at,
    provider,
    imap_host,
    imap_port,
    imap_security,
    smtp_host,
    smtp_port,
    smtp_security,
    auth_method,
    imap_password,
    oauth_provider,
    oauth_client_id,
    oauth_client_secret,
    oauth_extra_scopes,
    imap_username,
    smtp_username,
    smtp_password,
    caldav_url,
    caldav_username,
    caldav_password,
    caldav_principal_url,
    caldav_home_url,
    calendar_provider,
    accept_invalid_certs,
    jmap_url,
    account_color,
    account_name,
    sort_order,
    is_deleting,
});

// ── Thread ──────────────────────────────────────────────────

impl FromRow for DbThread {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let to_addresses = if row.as_ref().column_index("to_addresses").is_ok() {
            row.get("to_addresses")?
        } else {
            None
        };
        Ok(Self {
            id: row.get("id")?,
            account_id: row.get("account_id")?,
            subject: row.get("subject")?,
            snippet: row.get("snippet")?,
            last_message_at: row.get("last_message_at")?,
            message_count: row.get("message_count")?,
            is_read: row.get::<_, i64>("is_read")? != 0,
            is_starred: row.get::<_, i64>("is_starred")? != 0,
            is_important: row.get::<_, i64>("is_important")? != 0,
            has_attachments: row.get::<_, i64>("has_attachments")? != 0,
            is_snoozed: row.get::<_, i64>("is_snoozed")? != 0,
            snooze_until: row.get("snooze_until")?,
            is_pinned: row.get::<_, i64>("is_pinned")? != 0,
            is_muted: row.get::<_, i64>("is_muted")? != 0,
            is_flag_complete: row.get::<_, i64>("is_flag_complete")? != 0,
            from_name: row.get("from_name")?,
            from_address: row.get("from_address")?,
            folder_message_id: if row.as_ref().column_index("folder_message_id").is_ok() {
                row.get("folder_message_id")?
            } else {
                None
            },
            to_addresses,
        })
    }
}

// ── Folder / label ──────────────────────────────────────────

impl_from_row!(DbFolder {
    id,
    account_id,
    name,
    bool visible,
    sort_order,
    imap_folder_path,
    imap_special_use,
    namespace_type,
    parent_id,
    optbool right_read,
    optbool right_add,
    optbool right_remove,
    optbool right_set_seen,
    optbool right_set_keywords,
    optbool right_create_child,
    optbool right_rename,
    optbool right_delete,
    optbool right_submit,
    optbool is_subscribed,
    bool is_undeletable,
});

impl_from_row!(DbLabel {
    id,
    account_id,
    name,
    bool visible,
    sort_order,
    server_color_bg,
    server_color_fg,
    user_color_bg,
    user_color_fg,
    bool is_undeletable,
});

// ── Contact ─────────────────────────────────────────────────

impl_from_row!(DbContact {
    id,
    email,
    display_name,
    avatar_url,
    frequency,
    last_contacted_at,
    notes,
    email2,
    phone,
    company,
    account_id,
    server_id,
    source,
});

// ── Attachment ──────────────────────────────────────────────

impl_from_row!(DbAttachment {
    id,
    message_id,
    account_id,
    filename,
    mime_type,
    size,
    remote_attachment_id,
    content_id,
    bool is_inline,
    content_hash,
});

// ── Filter Rule ─────────────────────────────────────────────

impl_from_row!(DbFilterRule {
    id,
    account_id,
    name,
    bool is_enabled,
    criteria_json,
    actions_json,
    sort_order,
    created_at,
});

// ── Smart Folder ────────────────────────────────────────────

impl_from_row!(DbSmartFolder {
    id,
    account_id,
    name,
    query,
    icon,
    color,
    sort_order,
    bool is_default,
    created_at,
});

// ── Smart Label Rule ────────────────────────────────────────

impl_from_row!(DbSmartLabelRule {
    id,
    account_id,
    label_id,
    ai_description,
    criteria_json,
    bool is_enabled,
    sort_order,
    created_at,
});

// ── Follow-Up Reminder ──────────────────────────────────────

impl_from_row!(DbFollowUpReminder {
    id,
    account_id,
    thread_id,
    message_id,
    remind_at,
    status,
    created_at,
});

// ── Quick Step ──────────────────────────────────────────────

impl_from_row!(DbQuickStep {
    id,
    account_id,
    name,
    description,
    shortcut,
    actions_json,
    icon,
    bool is_enabled,
    bool continue_on_error,
    sort_order,
    created_at,
});

// ── Task ────────────────────────────────────────────────────

impl_from_row!(DbTask {
    id,
    account_id,
    title,
    description,
    priority,
    is_completed,
    completed_at,
    due_date,
    parent_id,
    thread_id,
    thread_account_id,
    sort_order,
    recurrence_rule,
    next_recurrence_at,
    tags_json,
    created_at,
    updated_at,
});

// ── Task Tag ────────────────────────────────────────────────

impl_from_row!(DbTaskTag {
    tag,
    account_id,
    color,
    sort_order,
    created_at,
});

// ── Bundle Rule ─────────────────────────────────────────────

impl_from_row!(DbBundleRule {
    id,
    account_id,
    bundle,
    is_bundled,
    delivery_enabled,
    delivery_schedule,
    last_delivered_at,
    created_at,
});

// ── Calendar ────────────────────────────────────────────────

impl_from_row!(DbCalendar {
    id,
    account_id,
    provider,
    remote_id,
    display_name,
    color,
    is_primary,
    is_visible,
    sync_token,
    ctag,
    created_at,
    updated_at,
    sort_order,
    is_default,
    provider_id,
    can_edit,
});

// ── Calendar Event ──────────────────────────────────────────

impl_from_row!(DbCalendarEvent {
    id,
    account_id,
    google_event_id,
    summary,
    description,
    location,
    start_time,
    end_time,
    is_all_day,
    status,
    organizer_email,
    attendees_json,
    html_link,
    updated_at,
    calendar_id,
    remote_event_id,
    etag,
    ical_data,
    uid,
    title,
    timezone,
    recurrence_rule,
    organizer_name,
    rsvp_status,
    created_at,
    availability,
    visibility,
    recurrence_id,
});

// ── Calendar Attendee ──────────────────────────────────────

impl_from_row!(DbCalendarAttendee {
    event_id,
    account_id,
    email,
    name,
    rsvp_status,
    is_organizer,
});

// ── Calendar Reminder ─────────────────────────────────────

impl_from_row!(DbCalendarReminder {
    id,
    event_id,
    account_id,
    minutes_before,
    method,
});

// ── Writing Style Profile ──────────────────────────────────

impl_from_row!(DbWritingStyleProfile {
    id,
    account_id,
    profile_text,
    sample_count,
    created_at,
    updated_at,
});

// ── Notification VIP ────────────────────────────────────────

impl_from_row!(DbNotificationVip {
    id,
    account_id,
    email_address,
    display_name,
    created_at,
});

// ── Image Allowlist ─────────────────────────────────────────

impl_from_row!(DbAllowlistEntry {
    id,
    account_id,
    sender_address,
    created_at,
});

// ── Phishing Allowlist ──────────────────────────────────────

impl_from_row!(DbPhishingAllowlistEntry {
    id,
    sender_address,
    created_at,
});

// ── Signature ───────────────────────────────────────────────

impl_from_row!(DbTemplate {
    id,
    name,
    subject,
    body_html,
});

impl_from_row!(DbBlockedSenderEntry {
    account_id,
    account_email,
    sender_address,
});

impl_from_row!(DbListSender {
    account_id,
    account_email,
    from_address,
    from_name,
    message_count,
    latest_message_id,
    latest_subject,
    list_unsubscribe,
    list_unsubscribe_post,
    auth_results,
});

impl_from_row!(DbCommitment {
    id,
    account_id,
    direction,
    text,
    person_name,
    person_address,
    due_date,
    thread_id,
    message_id,
    done_at,
    created_at,
    updated_at,
});

impl_from_row!(DbSignature {
    id,
    account_id,
    name,
    body_html,
    body_text,
    is_default,
    is_reply_default,
    sort_order,
    source,
    server_id,
    server_html_hash,
    last_synced_at,
    created_at,
});

// ── Send-As Alias ──────────────────────────────────────────

impl_from_row!(DbSendAsAlias {
    id,
    account_id,
    email,
    display_name,
    reply_to_address,
    signature_id,
    is_primary,
    is_default,
    treat_as_alias,
    verification_status,
    created_at,
});

// ── Local Draft ────────────────────────────────────────────

impl_from_row!(DbLocalDraft {
    id,
    account_id,
    to_addresses,
    cc_addresses,
    bcc_addresses,
    subject,
    body_html,
    reply_to_message_id,
    thread_id,
    from_email,
    signature_id,
    remote_draft_id,
    attachments,
    signature_separator_index,
    created_at,
    updated_at,
    sync_status,
});

// ── Scheduled Email ────────────────────────────────────────

impl_from_row!(DbScheduledEmail {
    id,
    account_id,
    to_addresses,
    cc_addresses,
    bcc_addresses,
    subject,
    body_html,
    reply_to_message_id,
    thread_id,
    scheduled_at,
    signature_id,
    attachment_paths,
    status,
    created_at,
    delegation,
    remote_message_id,
    remote_status,
    timezone,
    from_email,
    error_message,
    retry_count,
});

// ── Subscription Entry ─────────────────────────────────────

impl_from_row!(SubscriptionEntry {
    from_address,
    from_name,
    latest_unsubscribe_header,
    latest_unsubscribe_post,
    message_count,
    latest_date,
    status,
});

// ── Simple helper types ─────────────────────────────────────

#[rustfmt::skip]
impl_from_row!(CategoryCount {
    category,
    count,
});

impl_from_row!(ThreadCategoryRow {
    thread_id,
    category,
});

#[rustfmt::skip]
impl_from_row!(SnoozedThread {
    id,
    account_id,
});

impl_from_row!(TriggeredFollowUp {
    id,
    account_id,
    thread_id,
    subject,
});

#[rustfmt::skip]
impl_from_row!(SortOrderItem {
    id,
    sort_order,
});

impl_from_row!(ImapMessageRow {
    id,
    imap_uid,
    imap_folder,
});

impl_from_row!(SpecialFolderRow {
    imap_folder_path,
    name,
});

impl_from_row!(ThreadInfoRow {
    id,
    subject,
    snippet,
    from_address,
});

impl_from_row!(FolderUnreadCount {
    folder_id,
    unread_count,
});

impl_from_row!(FolderAccountUnreadCount {
    folder_id,
    account_id,
    unread_count,
});

impl_from_row!(ThreadBundleWithManual {
    bundle,
    bool is_manual,
});

impl_from_row!(AttachmentSender {
    from_address,
    from_name,
    count,
});

// ── Contact Stats ───────────────────────────────────────────

impl_from_row!(ContactStats {
    email_count as "cnt",
    first_email as "first_date",
    last_email as "last_date",
});

// ── Same Domain Contact ────────────────────────────────────

impl_from_row!(SameDomainContact {
    email,
    display_name,
    avatar_url,
});

// ── Recent Thread ──────────────────────────────────────────

impl_from_row!(RecentThread {
    thread_id,
    subject,
    last_message_at,
});

// ── Contact Attachment Row ─────────────────────────────────

impl_from_row!(ContactAttachmentRow {
    filename,
    mime_type,
    size,
    date,
});

// ── Contact Group ──────────────────────────────────────────

impl_from_row!(DbContactGroup {
    id,
    name,
    member_count,
    created_at,
    updated_at,
});

// ── Contact Group Member ───────────────────────────────────

impl_from_row!(DbContactGroupMember {
    member_type,
    member_value,
});

// ── Backfill Row ───────────────────────────────────────────

impl_from_row!(BackfillRow {
    thread_id,
    subject,
    snippet,
    from_address,
    from_name,
    to_addresses,
    has_attachments,
    id,
});

// ── Uncached Attachment ────────────────────────────────────

impl_from_row!(UncachedAttachment {
    id,
    message_id,
    account_id,
    size,
    remote_attachment_id,
});
