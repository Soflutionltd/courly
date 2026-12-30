use super::context::ActionContext;
use super::dispatch_target::{
    dispatch_send_intent_mark, engine_error_to_action_error, resolve_message_object_id,
};
use super::log::MutationLog;
use super::outcome::{ActionError, ActionOutcome, RemoteFailureKind};
use crate::send::{
    SendIntent, SendRequest, delete_local_draft, mark_draft_failed, mark_send_intent_local,
    to_conduit_send_request,
};
use crate::sync::SyncRuntime;
use conduit_types::{AccountId, DraftHandle, ObjectId};
use std::time::SystemTime;

/// Send an email: build MIME, persist draft, dispatch to provider.
///
/// On success, the `local_drafts` row is deleted - the sent message
/// will arrive through provider sync as a thread in the Sent folder,
/// so the local row has no further purpose. Returns plain
/// `ActionOutcome::Success`.
///
/// On any failure (MIME build, DB, or provider), returns `Failed` and
/// marks the draft as `'failed'` if it was persisted. `LocalOnly` is
/// not used for send - the desired outcome is delivery, not local
/// persistence.
pub async fn send_email(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    request: SendRequest,
) -> ActionOutcome {
    send_email_inner(ctx, sync_runtime, request, None).await
}

pub async fn send_scheduled(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    request: SendRequest,
    scheduled_at: SystemTime,
) -> ActionOutcome {
    send_email_inner(ctx, sync_runtime, request, Some(scheduled_at)).await
}

async fn send_email_inner(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    mut request: SendRequest,
    scheduled_at: Option<SystemTime>,
) -> ActionOutcome {
    let mut mlog = MutationLog::begin("send_email", &request.account_id, &request.draft_id);

    // 1. Persist draft and transition to sending in one write.
    //
    //    Both `db_save_local_draft` and `mark_draft_sending` are async helpers
    //    that take `&ReadDbState`. Inside spawn_blocking we already hold the Mutex
    //    lock, so we inline the equivalent SQL rather than calling the async
    //    helpers. The validation logic is identical.
    let db = ctx.write_db.clone();
    let draft_id = request.draft_id.clone();
    let account_id = request.account_id.clone();
    let thread_id = request.thread_id.clone();
    let source_message_id = request.source_message_id.clone();
    let send_intent = request.intent;
    // Clone for use after the spawn_blocking closure moves the originals.
    let draft_id_outer = draft_id.clone();
    let account_id_outer = account_id.clone();
    let source_message_id_outer = source_message_id.clone();
    // Compute the persisted draft columns up front as owned locals so the
    // write closure captures only these (not `request`), leaving `request`
    // live for the engine dispatch and scheduled-send bookkeeping below.
    let to_joined = request.to.join(", ");
    let cc_joined = request.cc.join(", ");
    let bcc_joined = request.bcc.join(", ");
    let subject = request.subject.clone();
    let body_html = request.body_html.clone();
    let in_reply_to = request.in_reply_to.clone();
    let from = request.from.clone();
    let attachment_metadata = match serde_json::to_string(
        &request
            .attachments
            .iter()
            .map(|att| {
                serde_json::json!({
                    "filename": att.filename,
                    "mime_type": att.mime_type,
                    "content_id": att.content_id,
                    "bytes": att.byte_len()
                })
            })
            .collect::<Vec<_>>(),
    ) {
        Ok(metadata) => metadata,
        Err(e) => {
            let outcome = ActionOutcome::Failed {
                error: ActionError::build(format!("serialize attachments: {e}")),
            };
            mlog.emit(&outcome);
            return outcome;
        }
    };

    let local_result = db
        .with_write_mapped(
            move |conn| {
                db::db::queries_extra::draft_lifecycle::persist_draft_pending_sync(
                    conn,
                    &draft_id,
                    &account_id,
                    &to_joined,
                    &cc_joined,
                    &bcc_joined,
                    subject.as_deref(),
                    &body_html,
                    in_reply_to.as_deref(),
                    thread_id.as_deref(),
                    &from,
                    &attachment_metadata,
                )
                .map_err(ActionError::db)?;

                let transitioned = db::db::queries_extra::draft_lifecycle::mark_draft_sending_sync(
                    conn, &draft_id,
                )
                .map_err(ActionError::db)?;
                if !transitioned {
                    return Err(ActionError::invalid_state(format!(
                        "Draft {draft_id} not found or already sending/sent"
                    )));
                }

                Ok(())
            },
            ActionError::db,
        )
        .await;

    match local_result {
        Ok(()) => {}
        Err(e) => {
            let outcome = ActionOutcome::Failed { error: e };
            mlog.emit(&outcome);
            return outcome;
        }
    };

    let Some(sync_runtime) = sync_runtime else {
        let _ = mark_draft_failed(&ctx.write_db, draft_id_outer).await;
        let outcome = ActionOutcome::Failed {
            error: ActionError::remote_with_kind(
                RemoteFailureKind::Transient,
                "resident sync engine unavailable for send",
            ),
        };
        mlog.emit(&outcome);
        return outcome;
    };
    let action_account = match sync_runtime
        .resident_action_account(&account_id_outer)
        .await
        .map_err(ActionError::remote)
    {
        Ok(account) => account,
        Err(error) => {
            let _ = mark_draft_failed(&ctx.write_db, draft_id_outer).await;
            let outcome = ActionOutcome::Failed { error };
            mlog.emit(&outcome);
            return outcome;
        }
    };

    if scheduled_at.is_some() {
        let account = AccountId(account_id_outer.clone());
        let gate = match action_account.engine.account_capabilities(&account) {
            Ok(capabilities) => scheduled_send_gate(capabilities.pim_methods.scheduled_send),
            Err(error) => Err(engine_error_to_action_error(error)),
        };
        if let Err(error) = gate {
            let _ = mark_draft_failed(&ctx.write_db, draft_id_outer).await;
            let outcome = ActionOutcome::Failed { error };
            mlog.emit(&outcome);
            return outcome;
        }
    }

    if let Err(error) =
        host_cloud_attachments(ctx, sync_runtime, &action_account, &mut request).await
    {
        let _ = mark_draft_failed(&ctx.write_db, draft_id_outer).await;
        let outcome = ActionOutcome::Failed { error };
        mlog.emit(&outcome);
        return outcome;
    }

    let conduit_request = match to_conduit_send_request(&request, scheduled_at) {
        Ok(request) => request,
        Err(error) => {
            let _ = mark_draft_failed(&ctx.write_db, draft_id_outer).await;
            let outcome = ActionOutcome::Failed { error };
            mlog.emit(&outcome);
            return outcome;
        }
    };

    let account = AccountId(account_id_outer.clone());
    let outcome = match action_account
        .engine
        .send_message(&account, conduit_request)
        .await
    {
        Ok(sent_message_id) => {
            mlog.set_remote_id(&sent_message_id.0);
            if let Some(scheduled_at) = scheduled_at
                && let Err(e) = mark_scheduled_delegated(
                    ctx,
                    &draft_id_outer,
                    &account_id_outer,
                    &request,
                    scheduled_at,
                    &sent_message_id.0,
                )
                .await
            {
                log::warn!("Scheduled-send local delegation record failed: {e}");
            }
            if send_intent != SendIntent::New {
                if let Some(source_message_id) = source_message_id_outer.as_deref() {
                    match resolve_message_object_id(
                        ctx,
                        &account_id_outer,
                        source_message_id,
                        action_account.provider,
                    )
                    .await
                    {
                        Ok(object_id) => {
                            if let Err(e) = dispatch_send_intent_mark(
                                &action_account,
                                &account_id_outer,
                                send_intent,
                                object_id,
                            )
                            .await
                            {
                                log::warn!("Provider send-intent writeback failed: {e}");
                            }
                        }
                        Err(e) => log::warn!("Provider send-intent id resolution failed: {e}"),
                    }
                }
                if let Err(e) = mark_send_intent_local(
                    &ctx.write_db,
                    account_id_outer.clone(),
                    source_message_id_outer,
                    send_intent,
                )
                .await
                {
                    log::warn!("Local send-intent writeback failed: {e}");
                }
            }
            // If the draft had already been synced to the server Drafts folder,
            // discard that remote copy now that the message has been sent.
            let draft_lookup_id = draft_id_outer.clone();
            if let Ok(Some(remote_draft_id)) = ctx
                .write_db
                .with_write(move |conn| {
                    db::db::queries_extra::draft_lifecycle::get_remote_draft_id_sync(
                        conn,
                        &draft_lookup_id,
                    )
                })
                .await
                && let Err(e) = action_account
                    .engine
                    .draft_discard(&account, DraftHandle(remote_draft_id))
                    .await
            {
                log::warn!(
                    "Post-send remote draft discard failed for {account_id_outer}/{draft_id_outer}: {e}"
                );
            }
            let _ = delete_local_draft(&ctx.write_db, draft_id_outer).await;
            ActionOutcome::Success
        }
        Err(e) => {
            let _ = mark_draft_failed(&ctx.write_db, draft_id_outer).await;
            if scheduled_at.is_some() {
                let _ = mark_scheduled_failed(ctx, &request.draft_id, &e.to_string()).await;
            }
            let uncertain = matches!(&e, conduit_sync::Error::Account(error)
                if error.recovery().requires_reconciliation());
            let error = if uncertain {
                ActionError::remote("send.uncertain")
            } else {
                engine_error_to_action_error(e)
            };
            ActionOutcome::Failed { error }
        }
    };
    mlog.emit(&outcome);
    outcome
}

/// Upload every attachment marked `CloudLink` and replace it in the outgoing
/// message with a download card appended to both the HTML and plain-text
/// bodies:
/// - Explicit `Gofile` -> Gofile (free anonymous public link, 10d inactivity)
/// - Explicit `MailAccount { account_id }` -> that mail account's OneDrive or
///   Google Drive via `host_attachment`
/// - Explicit `StorageAccount { storage_id }` -> standalone storage-only
///   OneDrive or Google Drive configured in Settings
/// - `Auto` -> global default from Settings, or sender's drive -> Gofile.
async fn host_cloud_attachments(
    ctx: &ActionContext,
    sync_runtime: &SyncRuntime,
    action_account: &crate::conduit::resident::ResidentActionAccount,
    request: &mut SendRequest,
) -> Result<(), ActionError> {
    let (linked, attached): (Vec<_>, Vec<_>) = std::mem::take(&mut request.attachments)
        .into_iter()
        .partition(|att| att.delivery == service_api::AttachmentDelivery::CloudLink);
    request.attachments = attached;
    if linked.is_empty() {
        return Ok(());
    }

    let default_host = crate::cloud_storage::load_default_host(&ctx.write_db).await;
    let sender_account_id = request.account_id.clone();

    let mut hosted = Vec::with_capacity(linked.len());
    for att in linked {
        let size = att.byte_len();
        let payload = match att.file_path {
            Some(path) => crate::cloud_storage::UploadPayload::File { path, size },
            None => crate::cloud_storage::UploadPayload::Memory(att.data),
        };
        let effective_host = match att.cloud_host {
            service_api::CloudAttachmentHost::Auto => default_host.clone(),
            explicit => explicit,
        };

        let (url, host_label) = match effective_host {
            service_api::CloudAttachmentHost::Auto => {
                let account = AccountId(sender_account_id.clone());
                let has_drive = action_account
                    .engine
                    .account_capabilities(&account)
                    .map_err(engine_error_to_action_error)?
                    .pim_methods
                    .host_attachment;
                if has_drive {
                    let url = upload_via_mail_account(
                        action_account,
                        &account,
                        &att.filename,
                        &att.mime_type,
                        size,
                        payload,
                    )
                    .await?;
                    (url, provider_host_label(action_account.provider))
                } else {
                    let url =
                        crate::gofile::upload_attachment(&att.filename, &att.mime_type, payload)
                            .await
                            .map_err(ActionError::invalid_state)?;
                    (url, "Gofile")
                }
            }
            service_api::CloudAttachmentHost::MailAccount { account_id } => {
                if account_id == sender_account_id {
                    let account = AccountId(account_id);
                    let url = upload_via_mail_account(
                        action_account,
                        &account,
                        &att.filename,
                        &att.mime_type,
                        size,
                        payload,
                    )
                    .await?;
                    (url, provider_host_label(action_account.provider))
                } else {
                    let target = sync_runtime
                        .resident_action_account(&account_id)
                        .await
                        .map_err(ActionError::remote)?;
                    let account = AccountId(account_id);
                    let url = upload_via_mail_account(
                        &target,
                        &account,
                        &att.filename,
                        &att.mime_type,
                        size,
                        payload,
                    )
                    .await?;
                    (url, provider_host_label(target.provider))
                }
            }
            service_api::CloudAttachmentHost::StorageAccount { storage_id } => {
                crate::cloud_storage::upload_to_storage_account(
                    &ctx.write_db,
                    &ctx.encryption_key,
                    &storage_id,
                    &att.filename,
                    &att.mime_type,
                    payload,
                )
                .await
                .map_err(ActionError::invalid_state)?
            }
            service_api::CloudAttachmentHost::Gofile => {
                let url = crate::gofile::upload_attachment(&att.filename, &att.mime_type, payload)
                    .await
                    .map_err(ActionError::invalid_state)?;
                (url, "Gofile")
            }
        };

        hosted.push(CloudLink {
            filename: att.filename,
            size,
            url,
            host_label,
        });
    }

    request.body_html = append_before_body_end(&request.body_html, &cloud_links_html(&hosted));
    request.body_text = format!("{}{}", request.body_text, cloud_links_text(&hosted));
    Ok(())
}

fn provider_host_label(provider: crate::conduit::ConduitProviderKind) -> &'static str {
    match provider {
        crate::conduit::ConduitProviderKind::Graph => "OneDrive",
        crate::conduit::ConduitProviderKind::Gmail => "Google Drive",
        _ => "Cloud",
    }
}

async fn upload_via_mail_account(
    target: &crate::conduit::resident::ResidentActionAccount,
    account: &AccountId,
    filename: &str,
    mime_type: &str,
    size: u64,
    payload: crate::cloud_storage::UploadPayload,
) -> Result<String, ActionError> {
    let has_drive = target
        .engine
        .account_capabilities(account)
        .map_err(engine_error_to_action_error)?
        .pim_methods
        .host_attachment;
    if !has_drive {
        return Err(ActionError::invalid_state(format!(
            "Selected account '{}' does not support cloud drive hosting",
            account.0
        )));
    }
    let data = payload
        .read_all()
        .await
        .map_err(ActionError::invalid_state)?;
    let meta = conduit_types::CloudUploadMeta::new(
        filename,
        mime_type,
        size,
        conduit_types::ShareScope::Anyone,
    );
    let link = target
        .engine
        .host_attachment(account, data, meta)
        .map_err(engine_error_to_action_error)?
        .await
        .map_err(|error| crate::conduit::account_error_to_action_error(&error))?;
    Ok(link.share_url)
}

struct CloudLink {
    filename: String,
    size: u64,
    url: String,
    host_label: &'static str,
}

fn cloud_links_html(links: &[CloudLink]) -> String {
    let mut html = String::from(
        "<div style=\"margin-top:20px;padding:14px 16px;border:1px solid #d0d7de;\
         border-radius:10px;background-color:#f6f8fa;\
         font-family:-apple-system,Segoe UI,Arial,sans-serif;font-size:14px;color:#1f2328\">",
    );
    for (idx, link) in links.iter().enumerate() {
        let top_border = if idx > 0 {
            "border-top:1px solid #e5e7eb;padding-top:10px;margin-top:10px;"
        } else {
            ""
        };
        html.push_str(&format!(
            "<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" \
             style=\"border-collapse:collapse;{top_border}\"><tr>\
             <td style=\"vertical-align:middle;padding-right:12px\">\
               <div style=\"font-weight:600;color:#1f2328\">{name}</div>\
               <div style=\"font-size:12px;color:#57606a;margin-top:2px\">{size} &middot; {host}</div>\
             </td>\
             <td align=\"right\" style=\"vertical-align:middle;white-space:nowrap\">\
               <a href=\"{url}\" style=\"display:inline-block;padding:8px 14px;\
                 background-color:#16b3b0;color:#ffffff;text-decoration:none;\
                 border-radius:6px;font-weight:600;font-size:13px\">Download</a>\
             </td>\
             </tr></table>",
            url = escape_html(&link.url),
            name = escape_html(&link.filename),
            size = human_size(link.size),
            host = escape_html(link.host_label),
        ));
    }
    html.push_str("</div>");
    html
}

fn cloud_links_text(links: &[CloudLink]) -> String {
    let mut text = String::from("\n\n");
    for link in links {
        text.push_str(&format!(
            "{} ({}, {}): {}\n",
            link.filename,
            human_size(link.size),
            link.host_label,
            link.url
        ));
    }
    text
}

/// Insert `block` just before the last `</body>` so it renders inside the
/// document; a fragment without a body tag gets it appended.
fn append_before_body_end(html: &str, block: &str) -> String {
    match html.to_ascii_lowercase().rfind("</body>") {
        Some(index) => format!("{}{}{}", &html[..index], block, &html[index..]),
        None => format!("{html}{block}"),
    }
}

fn escape_html(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            other => escaped.push(other),
        }
    }
    escaped
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Keep the remote handle until discard is confirmed, so a failed
/// deletion can be retried instead of being reported as successful.
pub async fn delete_draft(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    account_id: &str,
    draft_id: &str,
) -> ActionOutcome {
    let mlog = MutationLog::begin("delete_draft", account_id, draft_id);
    let outcome = match discard_saved_draft(ctx, sync_runtime, account_id, draft_id).await {
        Ok(()) => ActionOutcome::Success,
        Err(error) => ActionOutcome::Failed { error },
    };
    mlog.emit(&outcome);
    outcome
}

async fn discard_saved_draft(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    account_id: &str,
    draft_id: &str,
) -> Result<(), ActionError> {
    use db::db::queries_extra::{db_get_local_draft_sync, delete_draft_sync};

    let id = draft_id.to_owned();
    let Some(draft) = ctx
        .write_db
        .with_write(move |conn| db_get_local_draft_sync(conn, &id))
        .await
        .map_err(ActionError::db)?
    else {
        return Ok(());
    };
    if draft.account_id != account_id {
        return Err(ActionError::db("draft account mismatch".to_owned()));
    }
    let mut graph = false;
    if let Some(handle) = &draft.remote_draft_id {
        let account = sync_runtime
            .ok_or_else(|| ActionError::remote("resident engine unavailable"))?
            .resident_action_account(account_id)
            .await
            .map_err(ActionError::remote)?;
        graph = matches!(account.provider, crate::conduit::ConduitProviderKind::Graph);
        match account
            .engine
            .draft_discard(
                &AccountId(account_id.to_owned()),
                DraftHandle(handle.clone()),
            )
            .await
        {
            Ok(()) => {}
            Err(conduit_sync::Error::Account(error))
                if matches!(error.kind(), conduit_types::AccountErrorKind::NotFound(_)) => {}
            Err(error) => return Err(engine_error_to_action_error(error)),
        }
    }

    ctx.write_db
        .with_write(move |conn| {
            let Some(current) = db_get_local_draft_sync(conn, &draft.id)? else {
                return Ok(());
            };
            // Timestamps have second precision. Compare the content as well.
            if current != draft {
                return Err("draft changed during deletion".to_owned());
            }
            let tx = conn.transaction().map_err(|error| error.to_string())?;
            if graph && let Some(message) = &draft.remote_draft_id {
                retire_graph_draft(&tx, &draft.account_id, message)?;
            }
            delete_draft_sync(&tx, &draft.id)?;
            tx.commit().map_err(|error| error.to_string())
        })
        .await
        .map_err(ActionError::db)
}

// Graph draft handles are message IDs. Once discard is acknowledged, the
// cached folder row must not outlive the local link and reopen as a copy.
pub(super) fn retire_graph_draft(
    tx: &db::db::WriteTxn<'_>,
    account: &str,
    message: &str,
) -> Result<(), String> {
    let removed = tx.execute(
        "DELETE FROM message_folders WHERE account_id = ?1 AND message_id = ?2 AND folder_id = 'DRAFT'",
        db::db::params![account, message],
    ).map_err(|error| error.to_string())?;
    if removed > 0 {
        tx.execute(
            "DELETE FROM thread_folders WHERE account_id = ?1 AND folder_id = 'DRAFT'
                AND thread_id = (SELECT thread_id FROM messages WHERE account_id = ?1 AND id = ?2)
                AND NOT EXISTS (SELECT 1 FROM messages m JOIN message_folders mf
                    ON mf.account_id = m.account_id AND mf.message_id = m.id
                    WHERE m.account_id = ?1 AND m.thread_id = thread_folders.thread_id AND mf.folder_id = 'DRAFT')",
            db::db::params![account, message],
        ).map_err(|error| error.to_string())?;
    }
    Ok(())
}

async fn mark_scheduled_delegated(
    ctx: &ActionContext,
    id: &str,
    account_id: &str,
    request: &SendRequest,
    scheduled_at: SystemTime,
    remote_message_id: &str,
) -> Result<(), String> {
    let id = id.to_string();
    let account_id = account_id.to_string();
    let to = request.to.join(", ");
    let cc = request.cc.join(", ");
    let bcc = request.bcc.join(", ");
    let subject = request.subject.clone();
    let body_html = request.body_html.clone();
    let reply_to_message_id = request.in_reply_to.clone();
    let thread_id = request.thread_id.clone();
    let from_email = request.from.clone();
    let attachment_paths = serde_json::to_string(
        &request
            .attachments
            .iter()
            .map(|att| {
                serde_json::json!({
                    "filename": att.filename,
                    "mime_type": att.mime_type,
                    "content_id": att.content_id,
                    "bytes": att.byte_len()
                })
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|e| format!("serialize scheduled attachments: {e}"))?;
    let scheduled_at = i64::try_from(
        scheduled_at
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|e| format!("scheduled time before epoch: {e}"))?
            .as_secs(),
    )
    .map_err(|e| format!("scheduled time out of range: {e}"))?;
    let remote_message_id = remote_message_id.to_string();
    ctx.write_db
        .with_write(move |conn| {
            conn.execute(
                "INSERT INTO scheduled_emails \
                 (id, account_id, to_addresses, cc_addresses, bcc_addresses, subject, \
                  body_html, reply_to_message_id, thread_id, scheduled_at, attachment_paths, \
                  status, delegation, remote_message_id, from_email) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, \
                         'delegated', 'server', ?12, ?13) \
                 ON CONFLICT(id) DO UPDATE SET \
                   account_id = ?2, to_addresses = ?3, cc_addresses = ?4, bcc_addresses = ?5, \
                   subject = ?6, body_html = ?7, reply_to_message_id = ?8, thread_id = ?9, \
                   scheduled_at = ?10, attachment_paths = ?11, status = 'delegated', \
                   delegation = 'server', remote_message_id = ?12, from_email = ?13, \
                   error_message = NULL",
                rusqlite::params![
                    id,
                    account_id,
                    to,
                    cc,
                    bcc,
                    subject,
                    body_html,
                    reply_to_message_id,
                    thread_id,
                    scheduled_at,
                    attachment_paths,
                    remote_message_id,
                    from_email,
                ],
            )
            .map_err(|e| format!("mark scheduled delegated: {e}"))?;
            Ok(())
        })
        .await
}

async fn mark_scheduled_failed(ctx: &ActionContext, id: &str, error: &str) -> Result<(), String> {
    let id = id.to_string();
    let error = error.to_string();
    ctx.write_db
        .with_write(move |conn| {
            conn.execute(
                "UPDATE scheduled_emails \
                 SET status = 'failed', error_message = ?1, retry_count = retry_count + 1 \
                 WHERE id = ?2",
                rusqlite::params![error, id],
            )
            .map_err(|e| format!("mark scheduled failed: {e}"))?;
            Ok(())
        })
        .await
}

pub async fn cancel_scheduled_send(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    account_id: &str,
    remote_message_id: &str,
) -> ActionOutcome {
    scheduled_send_lifecycle(ctx, sync_runtime, account_id, remote_message_id, None).await
}

pub async fn reschedule_send(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    account_id: &str,
    remote_message_id: &str,
    scheduled_at: SystemTime,
) -> ActionOutcome {
    scheduled_send_lifecycle(
        ctx,
        sync_runtime,
        account_id,
        remote_message_id,
        Some(scheduled_at),
    )
    .await
}

async fn scheduled_send_lifecycle(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    account_id: &str,
    remote_message_id: &str,
    scheduled_at: Option<SystemTime>,
) -> ActionOutcome {
    // Handle locally delegated scheduled emails directly in SQLite (no server
    // round-trip needed for IMAP / Gmail local schedules).
    let lookup_id = remote_message_id.to_string();
    let local_row: Option<(String, Option<String>)> = ctx
        .write_db
        .with_write(move |conn| {
            match conn.query_row(
                "SELECT id, attachment_paths FROM scheduled_emails \
                 WHERE delegation = 'local' AND status IN ('pending', 'failed') \
                   AND (id = ?1 OR remote_message_id = ?1) \
                 LIMIT 1",
                rusqlite::params![lookup_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            ) {
                Ok(pair) => Ok(Some(pair)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(format!("lookup local scheduled: {e}")),
            }
        })
        .await
        .ok()
        .flatten();

    if let Some((local_id, meta_json)) = local_row {
        let scheduled_at_unix = match scheduled_at
            .map(|at| {
                at.duration_since(SystemTime::UNIX_EPOCH)
                    .map_err(|e| {
                        ActionError::invalid_state(format!("scheduled time before epoch: {e}"))
                    })
                    .and_then(|d| {
                        i64::try_from(d.as_secs()).map_err(|e| {
                            ActionError::invalid_state(format!("scheduled time out of range: {e}"))
                        })
                    })
            })
            .transpose()
        {
            Ok(ts) => ts,
            Err(error) => return ActionOutcome::Failed { error },
        };
        let id_update = local_id.clone();
        let res = ctx
            .write_db
            .with_write(move |conn| {
                if let Some(ts) = scheduled_at_unix {
                    conn.execute(
                        "UPDATE scheduled_emails SET scheduled_at = ?1, status = 'pending', error_message = NULL WHERE id = ?2",
                        rusqlite::params![ts, id_update],
                    )
                } else {
                    conn.execute(
                        "UPDATE scheduled_emails SET status = 'canceled' WHERE id = ?1",
                        rusqlite::params![id_update],
                    )
                }
                .map_err(|e| format!("update local scheduled: {e}"))?;
                Ok(())
            })
            .await;
        if scheduled_at.is_none()
            && let Some(json) = meta_json
            && let Ok(meta) =
                serde_json::from_str::<crate::scheduled_runner::LocalScheduledMeta>(&json)
            && let Some(first_att) = meta.attachments.first()
            && let Some(vault_dir) = first_att.vault_path.parent()
        {
            let _ = std::fs::remove_dir_all(vault_dir);
        }
        return match res {
            Ok(()) => ActionOutcome::Success,
            Err(e) => ActionOutcome::Failed {
                error: ActionError::db(e),
            },
        };
    }

    let Some(sync_runtime) = sync_runtime else {
        return ActionOutcome::Failed {
            error: ActionError::remote_with_kind(
                RemoteFailureKind::Transient,
                "resident sync engine unavailable for scheduled send",
            ),
        };
    };
    let action_account = match sync_runtime.resident_action_account(account_id).await {
        Ok(account) => account,
        Err(error) => {
            return ActionOutcome::Failed {
                error: ActionError::remote(error),
            };
        }
    };
    let account = AccountId(account_id.to_string());
    let gate = match action_account.engine.account_capabilities(&account) {
        Ok(capabilities) => scheduled_send_gate(capabilities.pim_methods.scheduled_send),
        Err(error) => Err(engine_error_to_action_error(error)),
    };
    if let Err(error) = gate {
        return ActionOutcome::Failed { error };
    }

    let remote = ObjectId(remote_message_id.to_string());
    let result = if let Some(scheduled_at) = scheduled_at {
        action_account
            .engine
            .reschedule_send(&account, remote, scheduled_at)
            .await
            .map(|new_id| Some(new_id.0))
    } else {
        action_account
            .engine
            .cancel_scheduled_send(&account, remote)
            .await
            .map(|()| None)
    };
    match result {
        Ok(new_remote_id) => {
            if let Err(error) =
                update_scheduled_status(ctx, remote_message_id, scheduled_at, new_remote_id).await
            {
                log::warn!("Scheduled-send local status update failed: {error}");
            }
            ActionOutcome::Success
        }
        Err(error) => ActionOutcome::Failed {
            error: engine_error_to_action_error(error),
        },
    }
}

/// Capability gate for scheduled send (A4). The provider's
/// `pim_methods.scheduled_send` flag is the single source of truth: a
/// `false` flag yields a user-safe `Unsupported`-class `ActionError`
/// before any wire round-trip. IMAP is statically `false` (FUTURERELEASE
/// is a per-connection EHLO truth courly treats as absent); Gmail
/// advertises as PIM-rich yet its REST API has no delayed-send lever, so
/// it too reports `false` - read the flag, never a hardcoded provider
/// allowlist.
fn scheduled_send_gate(scheduled_send_supported: bool) -> Result<(), ActionError> {
    if scheduled_send_supported {
        Ok(())
    } else {
        Err(ActionError::remote_with_kind(
            RemoteFailureKind::Permanent,
            "scheduled send is not supported for this account",
        ))
    }
}

async fn update_scheduled_status(
    ctx: &ActionContext,
    remote_message_id: &str,
    scheduled_at: Option<SystemTime>,
    new_remote_id: Option<String>,
) -> Result<(), String> {
    let remote_message_id = remote_message_id.to_string();
    let new_remote_id = new_remote_id.unwrap_or_else(|| remote_message_id.clone());
    let scheduled_at_unix = scheduled_at
        .map(|at| {
            at.duration_since(SystemTime::UNIX_EPOCH)
                .map_err(|e| format!("scheduled time before epoch: {e}"))
                .and_then(|duration| {
                    i64::try_from(duration.as_secs())
                        .map_err(|e| format!("scheduled time out of range: {e}"))
                })
        })
        .transpose()?;
    ctx.write_db
        .with_write(move |conn| {
            if let Some(scheduled_at) = scheduled_at_unix {
                conn.execute(
                    "UPDATE scheduled_emails \
                     SET scheduled_at = ?1, remote_message_id = ?2, status = 'delegated' \
                     WHERE remote_message_id = ?3",
                    rusqlite::params![scheduled_at, new_remote_id, remote_message_id],
                )
            } else {
                conn.execute(
                    "UPDATE scheduled_emails SET status = 'canceled' WHERE remote_message_id = ?1",
                    rusqlite::params![remote_message_id],
                )
            }
            .map_err(|e| format!("update scheduled status: {e}"))?;
            Ok(())
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_send_capability_gate() {
        // A scheduled-send-incapable provider (IMAP, Gmail-in-practice)
        // is rejected at the gate with a permanent, user-safe error and
        // NO wire round-trip is attempted.
        let rejected = scheduled_send_gate(false);
        let error = rejected.expect_err("incapable provider must be rejected");
        assert!(
            matches!(
                error,
                ActionError::Remote {
                    kind: RemoteFailureKind::Permanent,
                    ..
                }
            ),
            "expected permanent remote error, got {error:?}"
        );

        // A capable provider (Graph/JMAP) passes the gate; the request
        // then stamps `SendRequest::scheduled` (covered by the
        // `to_conduit_send_request` schedule round-trip test in
        // `crate::send`).
        assert!(scheduled_send_gate(true).is_ok());
    }

    fn sample_link() -> CloudLink {
        CloudLink {
            filename: "plans <final>.zip".to_string(),
            size: 300 * 1024 * 1024,
            url: "https://example.com/s?a=1&b=2".to_string(),
            host_label: "OneDrive",
        }
    }

    #[test]
    fn cloud_link_block_lands_inside_the_body() {
        let html = append_before_body_end(
            "<html><BODY><p>Hi</p></BODY></html>",
            &cloud_links_html(&[sample_link()]),
        );
        let block_at = html.find("plans &lt;final&gt;.zip").expect("escaped name");
        let body_end = html.find("</BODY>").expect("body end kept");
        assert!(
            block_at < body_end,
            "block must render inside the body: {html}"
        );
        assert!(html.contains("href=\"https://example.com/s?a=1&amp;b=2\""));
        assert!(html.contains("300.0 MB"));
        assert!(html.contains("OneDrive"));
        assert!(html.contains(">Download</a>"));
    }

    #[test]
    fn cloud_link_block_appends_to_a_fragment() {
        let html = append_before_body_end("<p>Hi</p>", "<div>x</div>");
        assert_eq!(html, "<p>Hi</p><div>x</div>");
    }

    #[test]
    fn cloud_link_text_lists_name_size_host_and_url() {
        assert_eq!(
            cloud_links_text(&[sample_link()]),
            "\n\nplans <final>.zip (300.0 MB, OneDrive): https://example.com/s?a=1&b=2\n"
        );
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
    }
}
