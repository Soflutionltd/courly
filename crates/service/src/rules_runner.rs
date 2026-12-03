//! Mail rules sweep.
//!
//! On each action-worker wakeup (any action, a `pending_ops.kick`, the UI's
//! 60 s tick) the sweep takes the inbox mail it has not seen yet, runs the
//! switched-on rules on it (`sync::rules`) and carries out their actions
//! through the standard action pipeline, so the provider moves the mail too
//! and the user can undo it like a click.
//!
//! A rule acts on mail that arrives after it was created, as Outlook's do;
//! older mail is reached with "Run now" (`run_rule_on_folder`). Each message
//! is recorded once evaluated, matched or not, and never evaluated again: a
//! thread the user moves back to the inbox stays there. The record only
//! covers the sweep's window and is pruned past it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use db::db::queries_extra::rules::{self as store, RuleMessageRow, StoredRule};
use sync::rules::{CompiledRule, RuleAction, RuleMessage, RuleSpec, matching_rules};
use types::{FolderId, LabelId};

use crate::actions::{ActionContext, ActionOutcome, MailOperation, batch_execute};
use crate::sync::SyncRuntime;

/// How far back the arrival sweep looks. Mail that reaches the inbox later
/// than this after its date is left to "Run now".
const WINDOW_MS: i64 = 3 * 24 * 60 * 60 * 1000;
/// Messages evaluated per wakeup; the rest waits for the next one.
const BATCH: u32 = 500;
/// "Run now" looks at this many of a folder's newest messages.
pub(crate) const RUN_NOW_LIMIT: u32 = 5000;

/// Compiled rules, rebuilt only when the stored rules change.
static COMPILED: Mutex<Option<(u64, Arc<Vec<CompiledRule>>)>> = Mutex::new(None);

fn fingerprint(rules: &[StoredRule]) -> u64 {
    let mut hasher = xxhash_rust::xxh3::Xxh3::new();
    for rule in rules {
        for part in [
            rule.id.as_str(),
            rule.account_id.as_str(),
            rule.name.as_str(),
            rule.criteria_json.as_str(),
            rule.actions_json.as_str(),
        ] {
            hasher.update(part.as_bytes());
            hasher.update(&[0]);
        }
        hasher.update(&rule.created_at.to_le_bytes());
    }
    hasher.digest()
}

fn compile_one(rule: &StoredRule) -> Result<CompiledRule, String> {
    let spec = RuleSpec::from_json(&rule.criteria_json, &rule.actions_json)?;
    CompiledRule::compile(
        rule.id.clone(),
        rule.account_id.clone(),
        rule.name.clone(),
        rule.created_at.saturating_mul(1000),
        spec,
    )
}

/// The enabled rules, compiled. A rule that no longer parses is skipped
/// and logged, never run half-understood.
fn compiled(rules: &[StoredRule]) -> Arc<Vec<CompiledRule>> {
    let key = fingerprint(rules);
    let mut slot = COMPILED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((cached_key, cached)) = slot.as_ref()
        && *cached_key == key
    {
        return Arc::clone(cached);
    }
    let built: Vec<CompiledRule> = rules
        .iter()
        .filter_map(|rule| match compile_one(rule) {
            Ok(compiled) => Some(compiled),
            Err(error) => {
                log::warn!("rules: rule {} skipped: {error}", rule.id);
                None
            }
        })
        .collect();
    let built = Arc::new(built);
    *slot = Some((key, Arc::clone(&built)));
    built
}

pub(crate) async fn drain_rules(ctx: &ActionContext, sync_runtime: Option<&SyncRuntime>) {
    let now = jiff::Timestamp::now().as_millisecond();
    let window_start = now - WINDOW_MS;
    let loaded = ctx
        .write_db
        .with_write(move |conn| {
            let rules = store::enabled_rules(conn)?;
            if rules.is_empty() {
                return Ok(None);
            }
            let oldest_rule = rules
                .iter()
                .map(|r| r.created_at * 1000)
                .min()
                .unwrap_or(now);
            store::prune_rule_evaluations(conn, window_start)?;
            let since = oldest_rule.max(window_start);
            let candidates = store::rule_candidates(conn, since, BATCH)?;
            let me = store::account_addresses(conn)?;
            Ok(Some((rules, candidates, me)))
        })
        .await;
    let (rules, candidates, me) = match loaded {
        Ok(Some(loaded)) => loaded,
        Ok(None) => return,
        Err(error) => {
            log::warn!("rules sweep: query failed: {error}");
            return;
        }
    };
    if candidates.is_empty() {
        return;
    }
    let rules = compiled(&rules);
    let seen: Vec<(String, String, i64)> = candidates
        .iter()
        .map(|m| (m.account_id.clone(), m.message_id.clone(), m.date))
        .collect();
    let acted = apply(ctx, sync_runtime, &rules, candidates, &me, true).await;
    if let Err(error) = ctx
        .write_db
        .with_write(move |conn| store::record_rule_evaluations(conn, &seen))
        .await
    {
        log::warn!("rules sweep: record failed: {error}");
    }
    if acted > 0 {
        log::info!("rules sweep: rules acted on {acted} message(s)");
    }
}

/// "Run now": one rule over a folder's newest messages, whatever their age
/// and whether the sweep saw them. Returns how many messages it acted on.
pub(crate) async fn run_rule_on_folder(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    rule_id: String,
    folder_id: String,
) -> Result<usize, String> {
    let lookup_id = rule_id.clone();
    let (rule, messages, me) = ctx
        .write_db
        .with_write(move |conn| {
            let rule = store::get_rule(conn, &lookup_id)?
                .ok_or_else(|| format!("rule {lookup_id} not found"))?;
            let messages = store::folder_messages_for_rules(
                conn,
                &rule.account_id,
                &folder_id,
                RUN_NOW_LIMIT,
            )?;
            let me = store::account_addresses(conn)?;
            Ok((rule, messages, me))
        })
        .await?;
    let mut compiled = compile_one(&rule)?;
    // "Run now" ignores the rule's start date.
    compiled.active_since_ms = i64::MIN;
    Ok(apply(ctx, sync_runtime, &[compiled], messages, &me, false).await)
}

/// The message facts `sync::rules` reads, with bodies loaded only for the
/// accounts whose rules look at them.
fn rule_messages(
    ctx: &ActionContext,
    rules: &[CompiledRule],
    rows: Vec<RuleMessageRow>,
) -> Vec<(RuleMessage, i64)> {
    let body_accounts: HashSet<&str> = rules
        .iter()
        .filter(|rule| rule.reads_body())
        .map(|rule| rule.account_id.as_str())
        .collect();
    let wanted: Vec<String> = rows
        .iter()
        .filter(|row| body_accounts.contains(row.account_id.as_str()))
        .map(|row| row.message_id.clone())
        .collect();
    let mut bodies: HashMap<String, String> = HashMap::new();
    if !wanted.is_empty() {
        match ctx.body_store.get_batch_sync(&wanted) {
            Ok(found) => {
                for body in found {
                    let text = body
                        .body_text
                        .or_else(|| body.body_html.map(|html| strip_tags(&html)))
                        .unwrap_or_default();
                    bodies.insert(body.message_id, text);
                }
            }
            Err(error) => log::warn!("rules: bodies unavailable: {error}"),
        }
    }
    rows.into_iter()
        .map(|row| {
            let date = row.date;
            let body = bodies.remove(&row.message_id);
            (
                RuleMessage {
                    account_id: row.account_id,
                    message_id: row.message_id,
                    thread_id: row.thread_id,
                    from_name: row.from_name,
                    from_address: row.from_address,
                    to: row.to_addresses,
                    cc: row.cc_addresses,
                    subject: row.subject,
                    body,
                    has_attachments: row.has_attachments,
                    is_mailing_list: row.is_mailing_list,
                    is_meeting_invite: row.is_meeting_invite,
                    size_bytes: row.raw_size,
                },
                date,
            )
        })
        .collect()
}

/// Text of an HTML body for word matching: tags dropped, entities left.
fn strip_tags(html: &str) -> String {
    let mut text = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    text
}

/// One pipeline operation and the messages it is aimed at.
struct Planned {
    account_id: String,
    thread_id: String,
    operation: MailOperation,
    /// `None` acts on the whole thread (labels, pin, mute: thread-wide
    /// by nature).
    message_ids: Option<Vec<String>>,
    rule_id: String,
}

fn operation_of(action: &RuleAction) -> (MailOperation, bool) {
    match action {
        RuleAction::MoveToFolder { folder_id } => (
            MailOperation::MoveToFolder {
                dest: FolderId::from(folder_id.as_str()),
                source: Some(FolderId::from("INBOX")),
            },
            true,
        ),
        RuleAction::AddLabel { label_id } => (
            MailOperation::AddLabel {
                label_id: LabelId::from(label_id.as_str()),
            },
            false,
        ),
        RuleAction::Archive => (MailOperation::Archive, true),
        RuleAction::Trash => (MailOperation::Trash, true),
        RuleAction::MarkRead => (MailOperation::SetRead { to: true }, true),
        RuleAction::Star => (MailOperation::SetStarred { to: true }, true),
        RuleAction::Pin => (MailOperation::SetPinned { to: true }, false),
        RuleAction::Mute => (MailOperation::SetMuted { to: true }, false),
        RuleAction::Spam => (MailOperation::SetSpam { to: true }, true),
    }
}

/// Evaluate and carry out. Returns the number of messages a rule acted on.
async fn apply(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    rules: &[CompiledRule],
    rows: Vec<RuleMessageRow>,
    me: &[(String, String)],
    respect_start: bool,
) -> usize {
    let mut addresses: HashMap<&str, HashSet<String>> = HashMap::new();
    for (account_id, email) in me {
        addresses
            .entry(account_id.as_str())
            .or_default()
            .insert(email.clone());
    }
    let empty = HashSet::new();
    let messages = rule_messages(ctx, rules, rows);

    // (account, thread, operation, whole thread?) -> messages, in first-seen
    // order so actions keep the rule's order.
    let mut planned: Vec<Planned> = Vec::new();
    let mut index: HashMap<(String, String, String, bool), usize> = HashMap::new();
    let mut acted = 0usize;
    let mut hits: HashMap<String, i64> = HashMap::new();
    for (message, date) in &messages {
        let me = addresses.get(message.account_id.as_str()).unwrap_or(&empty);
        let matched: Vec<&CompiledRule> = matching_rules(rules, message, me)
            .into_iter()
            .filter(|rule| !respect_start || *date >= rule.active_since_ms)
            .collect();
        if matched.is_empty() {
            continue;
        }
        acted += 1;
        for rule in matched {
            *hits.entry(rule.id.clone()).or_default() += 1;
            for action in &rule.spec.actions {
                let (operation, per_message) = operation_of(action);
                let key = (
                    message.account_id.clone(),
                    message.thread_id.clone(),
                    format!("{operation:?}"),
                    per_message,
                );
                match index.get(&key) {
                    Some(&at) => {
                        if let Some(ids) = planned[at].message_ids.as_mut() {
                            ids.push(message.message_id.clone());
                        }
                    }
                    None => {
                        index.insert(key, planned.len());
                        planned.push(Planned {
                            account_id: message.account_id.clone(),
                            thread_id: message.thread_id.clone(),
                            operation,
                            message_ids: per_message.then(|| vec![message.message_id.clone()]),
                            rule_id: rule.id.clone(),
                        });
                    }
                }
            }
        }
    }

    for step in planned {
        let scoped;
        let step_ctx = match step.message_ids {
            Some(ids) => {
                scoped = ActionContext {
                    only_messages: Some(ids.into()),
                    ..ctx.clone()
                };
                &scoped
            }
            None => ctx,
        };
        let outcomes = batch_execute(
            step_ctx,
            sync_runtime,
            vec![(
                step.account_id.clone(),
                step.thread_id.clone(),
                step.operation,
            )],
        )
        .await;
        if let Some(ActionOutcome::Failed { error }) = outcomes.first() {
            log::warn!(
                "rules: rule {} on {}/{} failed: {}",
                step.rule_id,
                step.account_id,
                step.thread_id,
                error.user_message(),
            );
        }
    }

    if !hits.is_empty() {
        let now = jiff::Timestamp::now().as_millisecond();
        let hits: Vec<(String, i64)> = hits.into_iter().collect();
        if let Err(error) = ctx
            .write_db
            .with_write(move |conn| {
                for (rule_id, count) in &hits {
                    store::record_rule_hits(conn, rule_id, *count, now)?;
                }
                Ok(())
            })
            .await
        {
            log::warn!("rules: hit count not recorded: {error}");
        }
    }
    acted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_bodies_lose_their_tags_for_word_matching() {
        assert_eq!(
            strip_tags("<p>Montant <b>120</b> EUR</p>")
                .split_whitespace()
                .collect::<Vec<_>>(),
            ["Montant", "120", "EUR"]
        );
    }

    #[test]
    fn moves_and_flags_aim_at_the_messages_labels_at_the_thread() {
        assert!(operation_of(&RuleAction::Archive).1);
        assert!(operation_of(&RuleAction::MarkRead).1);
        assert!(
            !operation_of(&RuleAction::AddLabel {
                label_id: "L".into()
            })
            .1
        );
        assert!(!operation_of(&RuleAction::Pin).1);
    }

    #[test]
    fn the_fingerprint_follows_every_stored_part() {
        let rule = StoredRule {
            id: "r".into(),
            account_id: "a".into(),
            name: "n".into(),
            is_enabled: true,
            criteria_json: "{}".into(),
            actions_json: "{}".into(),
            sort_order: 0,
            created_at: 1,
            hit_count: 0,
            last_hit_at: None,
        };
        let mut changed = rule.clone();
        changed.criteria_json = "{ }".into();
        assert_ne!(
            fingerprint(std::slice::from_ref(&rule)),
            fingerprint(&[changed])
        );
        let mut renamed = rule.clone();
        renamed.name = "other".into();
        assert_ne!(
            fingerprint(std::slice::from_ref(&rule)),
            fingerprint(&[renamed])
        );
        assert_eq!(
            fingerprint(std::slice::from_ref(&rule)),
            fingerprint(&[rule])
        );
    }
}
